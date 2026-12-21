//! Provider-agnostic LLM client.
//!
//! Four wire formats cover every provider HARU talks to, plus a local-server
//! wrapper: [`dialect::OpenAiDialect`] (Chat Completions),
//! [`dialect::ResponsesDialect`] (OpenAI Responses),
//! [`dialect::AnthropicDialect`] (Messages), [`dialect::GeminiDialect`] and
//! [`dialect::LocalDialect`]. Everything a caller needs to pick a provider or
//! a model lives in [`catalog`] and [`router`].
//!
//! ```ignore
//! use haru_lib::llm::{Client, LlmRequest};
//!
//! async fn demo(client: Client) -> Result<(), haru_lib::llm::LlmError> {
//!     let req = LlmRequest::new("claude-sonnet-5", "explain this traceback");
//!     let resp = client.generate(&req, "anthropic", Some("sk-...")).await?;
//!     println!("{}", resp.text);
//!     Ok(())
//! }
//! ```
//!
//! # Credential boundary
//!
//! [`Client::generate`] and [`Client::stream`] take the API key as an
//! argument. This module never reads a keyring, a file, or a settings store -
//! the caller resolves which key belongs to which provider and hands it over.
//! That keeps one function responsible for every credential decision instead of
//! scattering key lookups across request builders.
//!
//! # Layout
//!
//! | module | responsibility |
//! |---|---|
//! | [`types`] | the request/response/event contract |
//! | [`error`] | failure classification + redaction |
//! | [`dialect`] | wire formats: build, parse, stream-fold |
//! | [`history`] | harness history -> native messages, repaired for every wire format |
//! | [`native_replay`] | exact provider reasoning details + bounded per-run cache |
//! | [`replay`] | task-local holder that scopes that cache to one run |
//! | [`catalog`] | providers, models, context windows, prices |
//! | [`router`] | task-type model selection |

pub mod catalog;
pub mod compat;
pub mod dialect;
pub mod error;
pub mod history;
pub mod native_replay;
pub mod replay;
pub mod router;
pub mod types;
pub mod warmup;

#[cfg(test)]
mod tests;

use std::time::Duration;

use serde_json::Value;
use tracing::{info, warn};

pub use catalog::{
    context_window_for, detect_provider, models_for, price_for, resolve_provider, AuthStyle,
    ModelInfo, Pricing, ProviderKind, DEFAULT_CONTEXT_WINDOW,
};
pub use dialect::{
    dialect_for, estimate_cost_usd, AnthropicDialect, Dialect, DialectId, GeminiDialect,
    LocalDialect, OpenAiDialect, PreparedRequest, ResponsesDialect, SseDecoder, SseEvent,
    StreamState,
};
pub use error::{redact_secrets, redact_url, LlmError};
pub use router::{
    candidates_for_kind, estimate_call_cost_usd, route, RouteDecision, RouteRequest, TaskKind,
};
pub use types::{
    ContentPart, FinishReason, ImageSource, LlmEvent, LlmMessage, LlmRequest, LlmResponse,
    MessageContent, Method, ProviderConfig, Role, ThinkingMode, ToolCall, ToolSpec, Usage,
};
pub use warmup::{warm_origin, WarmReport, WARM_TIMEOUT};

/// Default per-call timeout for a non-streaming request. Streaming turns are
/// unbounded on purpose: a long agent turn should not be killed by the same
/// deadline as a classification call.
const DEFAULT_TIMEOUT_MS: u64 = 600_000;

const CONNECT_TIMEOUT_SECS: u64 = 30;

/// The longest a stream may go without producing a byte.
///
/// Generous, because a reasoning model can legitimately think for a while
/// before its first token. Its job is to catch a *stall* - a provider that
/// returned headers and then went quiet - not to bound total generation time,
/// which a reasoning turn would blow through.
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

pub struct Client {
    http: reqwest::Client,
    /// Copilot-only transport. Redirects are restricted to the same origin so
    /// a Copilot credential cannot be forwarded to another host. Every other
    /// provider keeps the default redirect behaviour.
    http_copilot: reqwest::Client,
    /// Longest a stream may go without producing a byte. See
    /// [`STREAM_IDLE_TIMEOUT`] for why this is a gap and not a total.
    idle_timeout: Duration,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

impl Default for Client {
    fn default() -> Self {
        Client::new().unwrap_or_else(|_| Client {
            // A client that cannot be built still has to exist so the caller
            // gets a real `LlmError` at send time rather than a panic at
            // construction. `prepare`/`send` surface the underlying failure.
            http: reqwest::Client::new(),
            http_copilot: reqwest::Client::builder()
                .redirect(crate::provider_models::same_origin_redirect_policy())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            idle_timeout: STREAM_IDLE_TIMEOUT,
        })
    }
}

/// One process-wide HTTP client per redirect policy.
///
/// Every `Client` used to build its own `reqwest::Client`, so every harness
/// run, sub-agent and editor request started with an empty pool and paid DNS,
/// TCP and TLS again. A `reqwest::Client` is an `Arc` over a connection pool,
/// so cloning the shared one hands every caller the same warm connections at
/// no cost. Two pools exist only because the Copilot transport restricts
/// redirects to the same origin.
fn shared_http() -> Result<&'static reqwest::Client, LlmError> {
    static SHARED: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            let started = std::time::Instant::now();
            let built = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
                .build()
                .map_err(|e| format!("could not build HTTP client: {e}"));
            tracing::debug!(
                target: "haru_lib::llm",
                elapsed_ms = started.elapsed().as_millis() as u64,
                ok = built.is_ok(),
                "shared LLM HTTP client initialized"
            );
            built
        })
        .as_ref()
        .map_err(|e| LlmError::Internal(e.clone()))
}

fn shared_http_copilot() -> Result<&'static reqwest::Client, LlmError> {
    static SHARED: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            let started = std::time::Instant::now();
            let built = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
                .redirect(crate::provider_models::same_origin_redirect_policy())
                .build()
                .map_err(|e| format!("could not build HTTP client: {e}"));
            tracing::debug!(
                target: "haru_lib::llm",
                elapsed_ms = started.elapsed().as_millis() as u64,
                ok = built.is_ok(),
                "shared Copilot HTTP client initialized"
            );
            built
        })
        .as_ref()
        .map_err(|e| LlmError::Internal(e.clone()))
}

/// The shared default-policy client. Warmup and tests use this to prove that a
/// connection opened here is the one a later turn reuses.
pub fn shared_http_client() -> Result<&'static reqwest::Client, LlmError> {
    shared_http()
}

/// The shared client a provider's requests use (Copilot has its own pool
/// because of its redirect policy).
pub fn shared_http_client_for(provider_id: &str) -> Result<&'static reqwest::Client, LlmError> {
    if provider_id == "github-copilot" {
        shared_http_copilot()
    } else {
        shared_http()
    }
}

impl Client {
    pub fn new() -> Result<Self, LlmError> {
        Ok(Client {
            http: shared_http()?.clone(),
            http_copilot: shared_http_copilot()?.clone(),
            idle_timeout: STREAM_IDLE_TIMEOUT,
        })
    }

    /// Shared HTTP client, for callers that want to reuse the connection pool.
    /// This is the default-policy client; Copilot requests use `http_copilot`.
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// The pooled client a provider's requests use. Exposed so warmup opens
    /// the same pool the turn will use instead of a lookalike.
    pub fn http_for_provider(&self, provider_id: &str) -> &reqwest::Client {
        if provider_id == "github-copilot" {
            &self.http_copilot
        } else {
            &self.http
        }
    }

    fn http_for(&self, provider: &ProviderKind) -> &reqwest::Client {
        self.http_for_provider(provider.id)
    }

    /// Resolve provider id -> dialect, and build the HTTP request. Everything
    /// here is testable without a network.
    pub fn prepare(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
    ) -> Result<PreparedRequest, LlmError> {
        self.prepare_inner_with_headers(req, provider_id, api_key, &[])
            .map(|(_, _, prepared)| prepared)
    }

    /// As [`Client::prepare`], with request headers the caller owns (for
    /// example OpenCode's `x-opencode-session`). Headers are merged after the
    /// dialect's own auth so a provider-specific contract can supplement it.
    pub fn prepare_inner(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
    ) -> Result<(Box<dyn Dialect>, ProviderKind, PreparedRequest), LlmError> {
        self.prepare_inner_with_headers(req, provider_id, api_key, &[])
    }

    pub fn prepare_inner_with_headers(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
        extra_headers: &[(String, String)],
    ) -> Result<(Box<dyn Dialect>, ProviderKind, PreparedRequest), LlmError> {
        let started = std::time::Instant::now();
        let provider = resolve_provider_arg(provider_id)?;

        // Fail before the round trip when the credential is obviously missing.
        if provider.requires_key
            && !provider.local
            && provider.id != "custom"
            && api_key.map(str::trim).filter(|k| !k.is_empty()).is_none()
        {
            return Err(LlmError::Auth(format!(
                "no API key configured for provider '{}'",
                provider.id
            )));
        }

        // A URL was passed instead of an id: sniff the provider and use the URL
        // as the base. This keeps the old `endpoint_url`-driven call sites
        // working while routing them through one code path.
        let (provider, base_override) = if looks_like_url(provider_id) {
            let detected = detect_provider(provider_id)
                .and_then(resolve_provider)
                .unwrap_or(provider);
            (detected, Some(provider_id.to_string()))
        } else {
            (provider, None)
        };

        // A model may be served over several wire APIs. Prefer the one the
        // harness speaks best (Chat Completions, then Responses, then
        // Messages); the provider catalog - not the model id - is the source
        // of truth, so a Responses-only model still runs instead of being
        // hidden or sent to the wrong endpoint.
        let endpoint_for_route = base_override.as_deref().unwrap_or(provider.base_url);
        let route = crate::provider_models::cached_model_route(
            provider.id,
            Some(endpoint_for_route),
            &req.model,
        );
        let dialect_id = route
            .as_ref()
            .and_then(|route| DialectId::from_route(&route.api))
            .unwrap_or(provider.dialect);
        // A route can live on a different base (Messages under /anthropic/v1).
        // Only trust it on the same origin; a user's custom proxy keeps its
        // own URL.
        let base_override = match route.as_ref().and_then(|route| route.base_url.as_deref()) {
            Some(route_base) if route_base_should_win(base_override.as_deref(), route_base) => {
                Some(route_base.to_string())
            }
            _ => base_override,
        };

        let mut cfg = ProviderConfig::new(provider.id)
            .with_key(api_key.map(str::to_string))
            .with_auth(provider.auth);
        cfg.headers.extend_from_slice(extra_headers);
        let cfg = match base_override {
            Some(url) => cfg.with_base_url(url),
            None => cfg,
        };

        let dialect = dialect_for(dialect_id);
        let prepared = dialect.build(req, &cfg)?;
        info!(
            target: "haru_lib::llm",
            "LLM request: provider={} dialect={} model={} stream={} url={} messages={} tools={} elapsed_ms={}",
            provider.id,
            dialect.id(),
            req.model,
            prepared.body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false),
            redact_url(&prepared.url),
            count_messages(&prepared.body),
            prepared
                .body
                .get("tools")
                .and_then(|v| v.as_array())
                .map(Vec::len)
                .unwrap_or(0),
            started.elapsed().as_millis() as u64,
        );
        Ok((dialect, provider, prepared))
    }

    /// One non-streaming request.
    pub async fn generate(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
    ) -> Result<LlmResponse, LlmError> {
        self.generate_with_headers(req, provider_id, api_key, &[])
            .await
    }

    pub async fn generate_with_headers(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
        extra_headers: &[(String, String)],
    ) -> Result<LlmResponse, LlmError> {
        let (dialect, provider, prepared) = self.prepare_inner_with_headers(
            &req.with_stream_flag(false),
            provider_id,
            api_key,
            extra_headers,
        )?;

        let timeout = Duration::from_millis(req.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
        let mut builder = self
            .http_for(&provider)
            .request(reqwest_method(prepared.method), &prepared.url)
            .timeout(timeout);
        for (name, value) in &prepared.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let resp = builder
            .body(prepared.body.to_string())
            .send()
            .await
            .map_err(|e| LlmError::from_transport(&e))?;

        let status = resp.status();
        let retry_after = resp_retry_after(&resp);
        let text = resp
            .text()
            .await
            .map_err(|e| LlmError::from_transport(&e))?;
        if !status.is_success() {
            return Err(status_error(status.as_u16(), &text, retry_after));
        }
        let body: Value = serde_json::from_str(&text).map_err(|e| {
            LlmError::BadResponse(format!(
                "provider returned non-JSON ({e}): {}",
                error::truncate(&redact_secrets(&text), 300)
            ))
        })?;

        let response = dialect.parse(&body)?;
        info!(
            target: "haru_lib::llm",
            "LLM response: model={} text_chars={} reasoning_chars={} tools={} finish={:?} tokens={}",
            req.model,
            response.text.chars().count(),
            response.reasoning.as_deref().map(str::len).unwrap_or(0),
            response.tool_calls.len(),
            response.finish_reason,
            response.usage.total_tokens(),
        );
        Ok(response)
    }

    /// Streamed request.
    ///
    /// `on_event` fires per fragment. The returned [`LlmResponse`] is the same
    /// value a non-streaming call would have produced, so callers that only
    /// want the final answer can ignore the callback entirely.
    ///
    /// For a dialect that cannot stream (Gemini), this performs exactly one
    /// real request and emits one event per field. The old client instead
    /// requested non-streaming and then chopped the result into 120-character
    /// pseudo-deltas, which made a fast local model look slow and a slow
    /// frontier model look instant.
    pub async fn stream(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
        mut on_event: impl FnMut(LlmEvent) + Send,
    ) -> Result<LlmResponse, LlmError> {
        self.stream_with_headers(req, provider_id, api_key, &[], &mut on_event)
            .await
    }

    pub async fn stream_with_headers(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
        extra_headers: &[(String, String)],
        mut on_event: impl FnMut(LlmEvent) + Send,
    ) -> Result<LlmResponse, LlmError> {
        self.run_stream(req, provider_id, api_key, extra_headers, &mut on_event)
            .await
    }

    /// [`Client::stream`] with cooperative cancellation: `cancel` resolving ends
    /// the turn with [`LlmError::Cancelled`].
    pub async fn stream_cancellable(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
        mut on_event: impl FnMut(LlmEvent) + Send,
        cancel: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> Result<LlmResponse, LlmError> {
        let cancel: CancelSignal = Box::pin(cancel);
        tokio::select! {
            biased;
            _ = cancel => Err(LlmError::Cancelled("cancelled by caller".into())),
            r = self.run_stream(req, provider_id, api_key, &[], &mut on_event) => r,
        }
    }

    async fn run_stream(
        &self,
        req: &LlmRequest,
        provider_id: &str,
        api_key: Option<&str>,
        extra_headers: &[(String, String)],
        on_event: &mut (dyn FnMut(LlmEvent) + Send),
    ) -> Result<LlmResponse, LlmError> {
        let (dialect, provider, prepared) = self.prepare_inner_with_headers(
            &req.with_stream_flag(true),
            provider_id,
            api_key,
            extra_headers,
        )?;

        if !dialect.supports_streaming() {
            let response = self
                .generate_with_headers(req, provider_id, api_key, extra_headers)
                .await?;
            for ev in response.clone().into_events() {
                on_event(ev);
            }
            return Ok(response);
        }

        let mut builder = self
            .http_for(&provider)
            .request(reqwest_method(prepared.method), &prepared.url);
        /* One timeout, and it is the idle one.
        `generate` uses a single total budget because a non-streaming reply has
        one natural end. A stream does not: it may run as long as the model
        keeps producing, so a wall-clock budget would kill long legitimate
        answers. What it must not do is *stall* - connect, get a 200, then
        never emit a byte. So the client's own `connect_timeout` covers the
        handshake, and the per-chunk budget below covers the silence. An
        overall `timeout` is explicitly none.
        Both were absent, so a provider that accepted the connection and went
        quiet held the request open forever, indistinguishable from a model
        thinking for a long time.

        No per-request `timeout()` is set: the client carries only a
        `connect_timeout`, so omitting it here is what makes the stream
        unbounded *in total* while still bounded when it stalls. */
        for (name, value) in &prepared.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        // `connect_timeout` only covers the TCP/TLS handshake. A server can
        // accept the request and then never write response headers (or write a
        // 200 and change its mind). Without this bound that state is
        // indistinguishable from a model thinking forever, because the stream
        // deliberately has no total timeout. Bound only this phase: once
        // headers arrive the healthy stream may run as long as it keeps
        // producing.
        let resp = match tokio::time::timeout(
            self.idle_timeout,
            builder.body(prepared.body.to_string()).send(),
        )
        .await
        {
            Ok(Ok(resp)) => resp,
            Ok(Err(e)) => return Err(LlmError::from_transport(&e)),
            Err(_) => {
                return Err(LlmError::Timeout(format!(
                    "no response headers from the provider for {}s",
                    self.idle_timeout.as_secs()
                )));
            }
        };

        let status = resp.status();
        if !status.is_success() {
            // Parse `retry-after` before touching the body: the header is the
            // part that decides retry policy, and the body itself may be the
            // thing that never finishes.
            let retry_after = resp_retry_after(&resp);
            let text = match tokio::time::timeout(self.idle_timeout, resp.text()).await {
                Ok(Ok(text)) => text,
                Ok(Err(e)) => format!(
                    "<error body read failed: {}>",
                    error::truncate(&redact_secrets(&e.to_string()), 300)
                ),
                Err(_) => format!(
                    "<error body not received within {}s>",
                    self.idle_timeout.as_secs()
                ),
            };
            // `status_error` remaps the status, so a 429 keeps its
            // `retry_after` even when the body never arrived.
            return Err(status_error(status.as_u16(), &text, retry_after));
        }

        let mut state = StreamState::new();
        let mut decoder = SseDecoder::new();
        // Buffered only until the dialect recognizes a frame, so the
        // "server ignored stream:true and sent one JSON body" fallback can
        // still see the whole body.
        let mut raw: Vec<u8> = Vec::new();
        // The stall budget is measured against semantic payload activity, not
        // every byte. A provider that sends `: keep-alive` comments forever has
        // still stopped answering; those frames must not reset the clock.
        let mut idle = IdleBudget::new(self.idle_timeout);

        {
            let mut stream = resp.bytes_stream();
            loop {
                let expired_before = idle.expired();
                let chunk = match next_with_idle(&mut stream, idle.remaining()).await {
                    Ok(Some(chunk)) => chunk,
                    // Clean end of stream.
                    Ok(None) => break,
                    // Replace the generic per-chunk timeout with the real
                    // stall explanation, including any keep-alives ignored.
                    Err(LlmError::Timeout(_)) => return Err(idle.stall_error()),
                    Err(other) => return Err(other),
                };
                if !state.recognized {
                    raw.extend_from_slice(&chunk);
                }
                let (events, semantic) = decoder.push_with_activity(&chunk);
                let comments = events
                    .iter()
                    .filter(|event| matches!(event, SseEvent::Comment(_)))
                    .count() as u64;
                idle.observe(semantic, comments);
                // A provider that drips comments faster than we poll must not
                // be able to keep a dead stream alive just because every
                // comment lands before the timer fires. Once the deadline has
                // passed, a chunk with no payload is a stall.
                if expired_before && !semantic {
                    return Err(idle.stall_error());
                }
                let stop = apply_events(dialect.as_ref(), &events, &mut state, on_event)?;
                if stop {
                    break;
                }
            }
            // Flush a trailing frame that arrived without its blank-line
            // terminator. Only safe at EOF, hence here and not per chunk.
            let tail = decoder.finish();
            apply_events(dialect.as_ref(), &tail, &mut state, on_event)?;
        }

        for out in state.take_pending_events() {
            on_event(out);
        }

        if !state.recognized {
            // Non-SSE body: the server ignored `stream: true` (or is a local
            // server that answered in one shot). Parse it as a whole.
            let text = String::from_utf8_lossy(&raw).to_string();
            if text.trim().is_empty() {
                return Err(LlmError::BadResponse("empty response body".into()));
            }
            let body: Value = serde_json::from_str(text.trim()).map_err(|e| {
                LlmError::BadResponse(format!(
                    "provider returned neither SSE nor JSON ({e}): {}",
                    error::truncate(&redact_secrets(&text), 300)
                ))
            })?;
            let response = dialect.parse(&body)?;
            for ev in response.clone().into_events() {
                on_event(ev);
            }
            return Ok(response);
        }

        let response = state.into_response();
        on_event(LlmEvent::Usage(response.usage));
        on_event(LlmEvent::Done(response.finish_reason.clone()));
        info!(
            target: "haru_lib::llm",
            "LLM stream complete: model={} text_chars={} tools={} finish={:?} tokens={}",
            req.model,
            response.text.chars().count(),
            response.tool_calls.len(),
            response.finish_reason,
            response.usage.total_tokens(),
        );
        Ok(response)
    }
}

type CancelSignal = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Fold a batch of frames into `state`, forwarding queued events to the
/// consumer. Returns `true` once the dialect says the stream is finished.
fn apply_events(
    dialect: &dyn Dialect,
    events: &[SseEvent],
    state: &mut StreamState,
    on_event: &mut (dyn FnMut(LlmEvent) + Send),
) -> Result<bool, LlmError> {
    for ev in events {
        let outcome = dialect.apply_stream_event(state, ev.clone());
        // Drain before propagating: an in-band `error` frame queues an
        // `LlmEvent::Error` that the consumer still needs to see.
        for out in state.take_pending_events() {
            on_event(out);
        }
        outcome?;
        if state.is_done() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn looks_like_url(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("http://") || t.starts_with("https://")
}

/// Whether a route's catalog base should replace the endpoint the caller
/// resolved.
///
/// Same origin means the route is a path-family variant of the same service
/// (`/openai/v1` vs `/anthropic/v1`), so the catalog's exact base is the right
/// one. A different origin is a user's proxy and must keep its own URL.
fn route_base_should_win(endpoint: Option<&str>, route_base: &str) -> bool {
    let Some(endpoint) = endpoint else {
        return true;
    };
    match (url::Url::parse(endpoint), url::Url::parse(route_base)) {
        (Ok(endpoint), Ok(route_base)) => {
            let (Some(endpoint_host), Some(route_host)) =
                (endpoint.host_str(), route_base.host_str())
            else {
                return false;
            };
            endpoint.scheme() == route_base.scheme()
                && endpoint.port_or_known_default() == route_base.port_or_known_default()
                && same_service(endpoint_host, route_host)
        }
        _ => false,
    }
}

/// Hosts that name the same service. `api.opencode.ai` is the legacy default
/// for an endpoint whose catalog base is `opencode.ai`; a proxy on an
/// unrelated host must never be rewritten.
fn same_service(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"))
}

fn resolve_provider_arg(provider_id: &str) -> Result<ProviderKind, LlmError> {
    if looks_like_url(provider_id) {
        return detect_provider(provider_id)
            .and_then(resolve_provider)
            .ok_or_else(|| LlmError::ModelNotFound(format!("unknown endpoint: {provider_id}")));
    }
    resolve_provider(provider_id).ok_or_else(|| {
        LlmError::ModelNotFound(format!(
            "unknown provider '{}' (known: {})",
            provider_id,
            catalog::providers()
                .iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })
}

fn reqwest_method(method: Method) -> reqwest::Method {
    match method {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
    }
}

/// Tracks the inter-chunk stall deadline for one stream.
///
/// The deadline only moves when a chunk carries semantic payload. SSE
/// keep-alive comments (`: ping`) are counted for diagnostics but are not
/// progress, which is what makes a "connected but dead" provider detectable
/// instead of immortal.
#[derive(Debug)]
struct IdleBudget {
    idle: Duration,
    deadline: std::time::Instant,
    ignored_comments: u64,
}

impl IdleBudget {
    fn new(idle: Duration) -> Self {
        Self {
            idle,
            deadline: std::time::Instant::now() + idle,
            ignored_comments: 0,
        }
    }

    /// Time left before this stream is considered stalled. A zero value is
    /// fine: `tokio::time::timeout` polls the stream once before checking its
    /// deadline, so an already-ready semantic chunk still wins the race.
    fn remaining(&self) -> Duration {
        self.remaining_at(std::time::Instant::now())
    }

    fn remaining_at(&self, now: std::time::Instant) -> Duration {
        self.deadline.saturating_duration_since(now)
    }

    fn expired(&self) -> bool {
        self.remaining_at(std::time::Instant::now()).is_zero()
    }

    fn observe(&mut self, semantic: bool, comments: u64) {
        self.observe_at(std::time::Instant::now(), semantic, comments);
    }

    fn observe_at(&mut self, now: std::time::Instant, semantic: bool, comments: u64) {
        if semantic {
            self.deadline = now + self.idle;
            self.ignored_comments = 0;
        } else {
            self.ignored_comments = self.ignored_comments.saturating_add(comments);
        }
    }

    fn stall_error(&self) -> LlmError {
        let comments = match self.ignored_comments {
            0 => String::new(),
            1 => " (1 SSE keep-alive comment ignored)".to_string(),
            n => format!(" ({n} SSE keep-alive comments ignored)"),
        };
        LlmError::Timeout(format!(
            "no semantic data from the provider for {}s mid-stream{comments}",
            self.idle.as_secs()
        ))
    }
}

/// Pull the next chunk off a response body under an inter-chunk stall budget.
///
/// Returns `Ok(None)` for a clean end of stream and `Err(Timeout)` when the
/// provider stops sending without ending the response. Those two must stay
/// distinguishable: the first is a finished answer, the second is a stall that
/// the caller may retry.
///
/// Split out from the stream loop so the stall path is testable without a real
/// socket - a fake stream that simply never yields exercises it in
/// milliseconds.
async fn next_with_idle<S, T>(stream: &mut S, idle: Duration) -> Result<Option<T>, LlmError>
where
    S: futures::Stream<Item = Result<T, reqwest::Error>> + Unpin,
{
    use futures::StreamExt;
    match tokio::time::timeout(idle, stream.next()).await {
        Ok(Some(item)) => Ok(Some(item.map_err(|e| LlmError::from_transport(&e))?)),
        Ok(None) => Ok(None),
        Err(_) => Err(LlmError::Timeout(format!(
            "no data from the provider for {}s mid-stream",
            idle.as_secs()
        ))),
    }
}

fn status_error(status: u16, body: &str, retry_after: Option<u64>) -> LlmError {
    let err = LlmError::from_status(status, body, retry_after);
    warn!(
        target: "haru_lib::llm",
        "LLM endpoint returned HTTP {status}: {}",
        error::truncate(&redact_secrets(body), 400)
    );
    err
}

/// `retry-after`, in seconds.
///
/// Both RFC forms are accepted. The seconds form is the common one, but the spec
/// also allows an HTTP-date, and a client that only parses the number silently
/// ignores a server that is being precise. The date form is resolved against the
/// current time and floored at zero, because a date already in the past means
/// "retry now", not "retry in the past".
fn resp_retry_after(resp: &reqwest::Response) -> Option<u64> {
    let raw = resp.headers().get("retry-after")?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs);
    }
    let when = httpdate_parse(raw)?;
    let now = std::time::SystemTime::now();
    let delta = when.duration_since(now).ok()?;
    Some(delta.as_secs())
}

/// Minimal HTTP-date parsing for `retry-after`.
///
/// Avoids a date-time dependency for what is at most seven fixed formats. Returns
/// `None` for anything unrecognised so the caller falls back to its own schedule.
fn httpdate_parse(raw: &str) -> Option<std::time::SystemTime> {
    // IMF-fixdate: Sun, 06 Nov 1994 08:49:37 GMT
    let rest = raw.split_once(", ")?.1;
    let mut parts = rest.split_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let time = parts.next()?;
    let mut hms = time.split(':');
    let hour: u64 = hms.next()?.parse().ok()?;
    let minute: u64 = hms.next()?.parse().ok()?;
    let second: u64 = hms.next()?.parse().ok()?;

    // Days since the Unix epoch, via the civil-from-days algorithm. Avoids a
    // crate for one header.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let secs = days * 86_400 + (hour * 3600 + minute * 60 + second) as i64;
    if secs < 0 {
        None
    } else {
        Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64))
    }
}

/// Rough message count for the request log; wire formats disagree on where
/// messages live, so this just looks in all three.
fn count_messages(body: &Value) -> usize {
    body.get("messages")
        .or_else(|| body.get("contents"))
        // Responses calls the turn list `input`.
        .or_else(|| body.get("input"))
        .and_then(|v| v.as_array())
        .map(Vec::len)
        .unwrap_or(0)
}

/// Header names that carry credentials. Used by callers that log a
/// [`PreparedRequest`] themselves.
pub fn is_secret_header(name: &str) -> bool {
    error::is_sensitive_header(name)
}
