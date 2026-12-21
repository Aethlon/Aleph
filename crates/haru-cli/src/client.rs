//! Backends the CLI can drive.
//!
//! * [`Desktop`] talks to the running HARU app over its authenticated loopback
//!   daemon. This is the full harness: real tools, Vanta, memory, worktrees and
//!   shared thread history with the desktop UI.
//! * [`Remote`] talks to a headless `haru-server` (Fly.io, a sprite, any host).
//!   It runs the task agent over HTTP + SSE and is the deployment path for the
//!   PR/bug agent.
//!
//! Both normalize into [`StreamEvent`], so the terminal renderer is written once.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use haru_config::{DaemonFile, GlobalConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default)]
pub struct RunRequest {
    pub dir: String,
    pub prompt: String,
    pub thread_id: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub api_key: Option<String>,
    pub mode: Option<String>,
    pub kind: Option<String>,
    pub apply: bool,
}

/// Compact execution-ledger progress for the terminal.
///
/// The daemon emits `session.execution_ledger` only when the ledger changed,
/// and only as its bounded projection (task ids, titles, snake_case status,
/// evidence/failure counts). The CLI reduces that to per-state counts: it
/// prints no titles, re-derives no ledger state and never reads a count as a
/// run outcome.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LedgerProgress {
    pub open: usize,
    pub accepted: usize,
    pub evidence: u64,
    pub failures: u64,
}

impl LedgerProgress {
    /// Counts from the `execution_ledger` projection. `None` when the payload
    /// carries no task list: an absent ledger is not an empty one.
    pub fn from_payload(payload: &Value) -> Option<Self> {
        let tasks = payload.get("execution_ledger")?.get("tasks")?.as_array()?;
        let mut progress = Self::default();
        for task in tasks {
            match task.get("status").and_then(Value::as_str) {
                Some("open") => progress.open += 1,
                Some("accepted") => progress.accepted += 1,
                // Unknown states are not guessed at.
                _ => {}
            }
            let evidence = task
                .get("evidence_count")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let failures = task
                .get("failure_count")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            progress.evidence = progress.evidence.saturating_add(evidence);
            progress.failures = progress.failures.saturating_add(failures);
        }
        Some(progress)
    }

    /// One concise line: non-zero counts only, fixed status order, no titles.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        for (count, label) in [(self.open, "open"), (self.accepted, "accepted")] {
            if count > 0 {
                parts.push(format!("{count} {label}"));
            }
        }
        if self.evidence > 0 {
            parts.push(format!("{} evidence", self.evidence));
        }
        if self.failures > 0 {
            parts.push(format!(
                "{} failure{}",
                self.failures,
                if self.failures == 1 { "" } else { "s" }
            ));
        }
        if parts.is_empty() {
            parts.push("empty".to_string());
        }
        format!("ledger · {}", parts.join(" · "))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    Text(String),
    ToolStart {
        name: String,
        hint: String,
    },
    ToolEnd {
        name: String,
        ok: bool,
        error: Option<String>,
    },
    Verification {
        ok: bool,
        detail: String,
    },
    Step {
        tokens: u64,
        tool_calls: u64,
    },
    /// Execution-ledger progress; the daemon sends it only when it changed.
    Ledger(LedgerProgress),
    /// The stream dropped and will re-attach after a backoff. The renderer can
    /// show a countdown; JSON output emits it as one parseable line.
    Retry {
        attempt: u32,
        delay_ms: u64,
    },
    Finish {
        summary: String,
    },
    Error(String),
    Notice(String),
}

#[derive(Debug)]
pub struct RunResult {
    pub status: String,
    pub error: Option<String>,
    /// The session (desktop) or task (remote) that ran, when known. Lets a
    /// follow-up `haru steer/cancel` or a `--json` caller refer to the run.
    pub session_id: Option<String>,
}

impl RunResult {
    /// Process exit code for a finished run: 0 success, 130 user-cancelled,
    /// 1 failure (including queued-but-never-started one-shots).
    pub fn exit_code(&self) -> i32 {
        exit_code_for_status(&self.status)
    }
}

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILURE: i32 = 1;
/// Conventional shell code for "the user pressed Ctrl+C".
pub const EXIT_CANCELLED: i32 = 130;

pub fn exit_code_for_status(status: &str) -> i32 {
    match status {
        "completed" => EXIT_OK,
        s if is_cancelled_status(s) => EXIT_CANCELLED,
        _ => EXIT_FAILURE,
    }
}

/// Statuses that mean the user (or a Stop) ended the run, not a failure.
pub fn is_cancelled_status(status: &str) -> bool {
    matches!(
        status,
        "cancelled" | "canceled" | "aborted" | "stopped" | "interrupted"
    )
}

/// Statuses after which a run will never emit again.
pub fn is_terminal_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "cancelled" | "canceled" | "aborted" | "stopped" | "interrupted"
    )
}

fn normalize_status(status: &str) -> String {
    if is_cancelled_status(status) {
        "cancelled".to_string()
    } else {
        status.to_string()
    }
}

pub enum Backend {
    Desktop(Desktop),
    Remote(Remote),
}

impl Backend {
    pub fn label(&self) -> String {
        match self {
            Backend::Desktop(desktop) => format!("desktop · {}", desktop.base_url()),
            Backend::Remote(remote) => format!("server · {}", remote.base_url),
        }
    }

    pub async fn run(
        &self,
        request: &RunRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<RunResult, String> {
        match self {
            Backend::Desktop(desktop) => desktop.run(request, on_event).await,
            Backend::Remote(remote) => remote.run(request, on_event).await,
        }
    }

    /// Like [`Backend::run`] but keeps plan/approval events typed for card
    /// rendering. The remote task loop has no such events, so it maps its flat
    /// stream into [`CliEvent::Stream`].
    pub async fn run_rich(
        &self,
        request: &RunRequest,
        on_event: &mut dyn FnMut(CliEvent) -> bool,
    ) -> Result<RunResult, String> {
        match self {
            Backend::Desktop(desktop) => desktop.run_rich(request, on_event).await,
            Backend::Remote(remote) => {
                let mut adapter = |event: StreamEvent| on_event(CliEvent::Stream(event));
                remote.run(request, &mut adapter).await
            }
        }
    }

    /// Scope future runs to a worktree checkout (desktop daemon `worktree`
    /// field). Kept as a setter with interior mutability so the interactive
    /// renderer does not need to rebuild the request shape.
    pub fn set_worktree(&self, worktree: Option<String>) {
        match self {
            Backend::Desktop(desktop) => desktop.set_worktree(worktree),
            Backend::Remote(_) => {}
        }
    }

    pub async fn threads(&self) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.threads().await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "threads live on the desktop daemon; the remote server runs standalone tasks (try `haru task`)",
            )),
        }
    }

    pub async fn thread(&self, thread_id: &str) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.thread(thread_id).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "threads live on the desktop daemon; the remote server runs standalone tasks (try `haru task`)",
            )),
        }
    }

    pub async fn runs(&self) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.runs().await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "run listing is a desktop daemon endpoint; remote tasks are one-shot",
            )),
        }
    }

    /// Quick backend status: the daemon's `/api/v1/status` object or the
    /// remote server's health + auth summary.
    pub async fn status(&self) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.status().await,
            Backend::Remote(remote) => remote.status().await,
        }
    }

    /// Tasks the headless server knows. The desktop equivalent is `runs`.
    pub async fn tasks(&self) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(_) => Err(ApiError::unsupported(
                "task listing is a headless-server endpoint; on the desktop use `haru runs` or `haru threads`",
            )),
            Backend::Remote(remote) => remote.tasks().await,
        }
    }

    pub async fn task_artifact(&self, task_id: &str) -> Result<String, ApiError> {
        match self {
            Backend::Desktop(_) => Err(ApiError::unsupported(
                "task artifacts are produced by the headless server; desktop runs keep their output in the thread",
            )),
            Backend::Remote(remote) => remote.task_artifact(task_id).await,
        }
    }

    pub async fn task_diff(&self, task_id: &str) -> Result<String, ApiError> {
        match self {
            Backend::Desktop(_) => Err(ApiError::unsupported(
                "task diffs are a headless-server endpoint; use the desktop Review tab for thread diffs",
            )),
            Backend::Remote(remote) => remote.task_diff(task_id).await,
        }
    }

    pub async fn queue(&self, dir: Option<&str>) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.queue(dir).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "the remote server has no project queue; tasks run one at a time",
            )),
        }
    }

    pub async fn cancel_queue(&self, queue_id: &str) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.cancel_queue(queue_id).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "the remote server has no project queue to cancel from",
            )),
        }
    }

    /// Queue a steer message for a running session. The receipt distinguishes
    /// `queued` (delivered at the next turn boundary) from `undelivered`
    /// (the session already ended) — HTTP 200 alone does not prove delivery.
    pub async fn steer(&self, session_id: &str, message: &str) -> Result<SteerReceipt, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.steer(session_id, message).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "remote tasks cannot be steered; cancel the task and resubmit with the new instruction",
            )),
        }
    }

    pub async fn approve_plan(&self, session_id: &str) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.approve_plan(session_id).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "remote tasks have no plan-approval gate",
            )),
        }
    }

    pub async fn reject_plan(&self, session_id: &str) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.reject_plan(session_id).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "remote tasks have no plan-approval gate",
            )),
        }
    }

    pub async fn pending_gates(&self, session_id: &str) -> Result<PendingGates, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.pending_gates(session_id).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "remote tasks have no approval or plan gates",
            )),
        }
    }

    pub async fn resolve_approval(
        &self,
        session_id: &str,
        approval_id: &str,
        approved: bool,
    ) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => {
                desktop
                    .resolve_approval(session_id, approval_id, approved)
                    .await
            }
            Backend::Remote(_) => Err(ApiError::unsupported(
                "remote tasks have no tool-approval gate",
            )),
        }
    }

    pub async fn pending_question(
        &self,
        session_id: &str,
    ) -> Result<Option<PendingQuestion>, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.pending_question(session_id).await,
            Backend::Remote(_) => Err(ApiError::unsupported("remote tasks have no question gate")),
        }
    }

    pub async fn answer_question(
        &self,
        session_id: &str,
        request: &AnswerRequest,
    ) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.answer_question(session_id, request).await,
            Backend::Remote(_) => Err(ApiError::unsupported("remote tasks have no question gate")),
        }
    }

    pub async fn skills(&self, dir: &str) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.skills(dir).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "skills are discovered from the project on the desktop daemon",
            )),
        }
    }

    /// Abort/cancel a session or task by id.
    pub async fn abort_run(&self, id: &str) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.abort(id).await,
            Backend::Remote(remote) => remote.abort(id).await,
        }
    }

    pub async fn memory_shared(&self, query: &str, limit: usize) -> Result<Value, ApiError> {
        match self {
            Backend::Desktop(desktop) => desktop.memory_shared(query, limit).await,
            Backend::Remote(_) => Err(ApiError::unsupported(
                "shared memory search is a desktop daemon endpoint; the remote server has no memory store",
            )),
        }
    }
}

/// Honest result of a steer request from the daemon (`steered` is kept for
/// the legacy contract; `status`/`reason` are the truth).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SteerReceipt {
    #[serde(default)]
    pub steered: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub steer_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

impl SteerReceipt {
    pub fn delivered(&self) -> bool {
        self.steered && self.status != "undelivered"
    }
}

/// The gates a session can be waiting on, as `/api/v1/runs/:id/pending`
/// reports them. Approval entries are the same payloads the desktop card
/// renders, kept as JSON so new fields do not need a CLI release.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PendingGates {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub aborted: bool,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub approvals: Vec<Value>,
    #[serde(default)]
    pub plan: Option<Value>,
}

impl PendingGates {
    pub fn approval_id(&self, entry: &Value) -> String {
        entry
            .get("approval_id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    }

    pub fn approval_ids(&self) -> Vec<String> {
        self.approvals
            .iter()
            .map(|entry| self.approval_id(entry))
            .collect()
    }

    pub fn approval_sentence(&self, approval_id: &str) -> String {
        self.approvals
            .iter()
            .find(|entry| self.approval_id(entry) == approval_id)
            .map(|entry| {
                entry
                    .get("sentence")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .unwrap_or_default()
    }

    pub fn plan_id(&self) -> Option<String> {
        self.plan
            .as_ref()
            .and_then(|plan| plan.get("plan_id"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    }
}

/// One question item from a ```question block.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct QuestionItem {
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, rename = "multiSelect")]
    pub multi_select: bool,
    #[serde(default)]
    pub allow_other: bool,
}

/// A question waiting on an answer in one thread.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PendingQuestion {
    #[serde(default)]
    pub question_id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default)]
    pub questions: Vec<QuestionItem>,
    #[serde(default)]
    pub allow_other: bool,
    #[serde(default)]
    pub answerable: bool,
    #[serde(default)]
    pub blocked_reason: Option<String>,
}

/// Body of `POST /api/v1/runs/:id/answer`. The daemon starts the follow-up run
/// the desktop composer would start, with the same provider overrides.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AnswerRequest {
    pub answer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}

// -- error classification -----------------------------------------------------

/// What went wrong with an API call, classified so the message can say what
/// to do next instead of dumping a raw HTTP line. The `message` is always
/// safe to print: secrets are scrubbed before it is built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiErrorKind {
    /// 401 — pairing token expired/revoked (or never issued).
    AuthExpired,
    /// 403 — authenticated but not allowed.
    Forbidden,
    /// 404 — session/thread/task does not exist (any more).
    NotFound,
    /// 409 — the resource changed under us; refresh and retry.
    Conflict,
    /// 429 — rate limited; honours `Retry-After` when the server sent one.
    RateLimited,
    /// Other 4xx — the request itself was rejected.
    BadRequest,
    /// 5xx — daemon/server fault; usually transient.
    ServerError,
    /// The request never completed (DNS, refused, reset).
    Transport,
    /// The request exceeded its deadline.
    Timeout,
    /// 2xx but the body was not the JSON the contract promises.
    InvalidResponse,
    /// The selected backend does not expose this operation at all.
    Unsupported,
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // status/retry_after_secs are read by tests and future callers
pub struct ApiError {
    pub kind: ApiErrorKind,
    pub status: Option<u16>,
    pub message: String,
    pub retry_after_secs: Option<u64>,
}

impl ApiError {
    pub fn new(kind: ApiErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            status: None,
            message: message.into(),
            retry_after_secs: None,
        }
    }

    pub fn unsupported(message: &str) -> Self {
        Self::new(ApiErrorKind::Unsupported, message.to_string())
    }

    pub fn transport(context: &str, error: &reqwest::Error, secrets: &[&str]) -> Self {
        let detail = redact(&error.to_string(), secrets);
        if error.is_timeout() {
            return Self::new(
                ApiErrorKind::Timeout,
                format!(
                    "{context}: request timed out ({detail}); the daemon may be busy — run `haru doctor`"
                ),
            );
        }
        Self::new(
            ApiErrorKind::Transport,
            format!(
                "{context}: could not reach the server ({detail}); is HARU running? `haru doctor` shows what is missing"
            ),
        )
    }

    pub fn transient(&self) -> bool {
        matches!(
            self.kind,
            ApiErrorKind::RateLimited
                | ApiErrorKind::ServerError
                | ApiErrorKind::Transport
                | ApiErrorKind::Timeout
        )
    }

    /// Append backend-specific guidance while keeping the classification and
    /// status intact.
    pub fn context(mut self, hint: &str) -> Self {
        let hint = hint.trim();
        if !hint.is_empty() {
            self.message = format!("{} · {hint}", self.message);
        }
        self
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ApiError {}

/// `Retry-After` is either delta-seconds or an HTTP date; only the delta
/// form is actionable here.
pub fn parse_retry_after(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

fn retry_suffix(retry_after_secs: Option<u64>) -> String {
    match retry_after_secs {
        Some(secs) => format!("; retry after {secs}s"),
        None => "; retry shortly".to_string(),
    }
}

/// Classify an HTTP failure into an actionable, secret-free message. The
/// daemon's own `error` field (when it is JSON) is kept as the detail.
pub fn classify_http(
    status: u16,
    retry_after_secs: Option<u64>,
    body: &str,
    secrets: &[&str],
) -> ApiError {
    let detail = error_detail(body, secrets);
    let (kind, headline) = match status {
        401 => (
            ApiErrorKind::AuthExpired,
            "authentication failed (HTTP 401): the pairing token was rejected or has expired; restart Aleph desktop to mint a new token, then retry"
                .to_string(),
        ),
        403 => (
            ApiErrorKind::Forbidden,
            "forbidden (HTTP 403): this token may not do that; re-pair the device in Settings → Remote"
                .to_string(),
        ),
        404 => (
            ApiErrorKind::NotFound,
            "not found (HTTP 404): the session, thread or task no longer exists; list current ones with `haru threads`"
                .to_string(),
        ),
        409 => (
            ApiErrorKind::Conflict,
            "conflict (HTTP 409): the run changed while the request was in flight; refresh its state and retry"
                .to_string(),
        ),
        429 => (
            ApiErrorKind::RateLimited,
            format!(
                "rate limited (HTTP 429){}",
                retry_suffix(retry_after_secs)
            ),
        ),
        500..=599 => (
            ApiErrorKind::ServerError,
            format!(
                "server error (HTTP {status}){}; if it persists run `haru doctor`",
                retry_suffix(retry_after_secs)
            ),
        ),
        400..=499 => (
            ApiErrorKind::BadRequest,
            format!("request rejected (HTTP {status})"),
        ),
        _ => (
            ApiErrorKind::ServerError,
            format!("unexpected HTTP {status}"),
        ),
    };
    let message = if detail.is_empty() {
        headline
    } else {
        format!("{headline} — {detail}")
    };
    ApiError {
        kind,
        status: Some(status),
        message,
        retry_after_secs,
    }
}

/// The daemon's JSON `error`/`message` field, scrubbed and truncated.
fn error_detail(body: &str, secrets: &[&str]) -> String {
    let from_json = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        value
            .get("error")
            .and_then(|error| {
                error.as_str().map(str::to_string).or_else(|| {
                    error
                        .get("message")
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                })
            })
            .or_else(|| {
                value
                    .get("message")
                    .and_then(|m| m.as_str())
                    .map(str::to_string)
            })
    });
    let raw = from_json.unwrap_or_else(|| body.trim().to_string());
    let scrubbed = redact(raw.trim(), secrets);
    scrubbed.chars().take(240).collect()
}

/// Remove secrets (and any `Bearer <value>` header echo) from text that is
/// about to be printed or returned as an error. Tokens must never reach logs.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        let secret = secret.trim();
        if secret.len() >= 4 {
            out = out.replace(secret, "***");
        }
    }
    // `Bearer <token>` spellings, case-insensitive on the scheme.
    let bytes = out.as_bytes();
    let mut result = String::with_capacity(out.len());
    let mut index = 0;
    while index < bytes.len() {
        let tail = &out[index..];
        let scheme_len = ["bearer ", "Bearer ", "BEARER "]
            .iter()
            .find(|scheme| tail.starts_with(**scheme))
            .map(|scheme| scheme.len());
        if let Some(len) = scheme_len {
            result.push_str(&tail[..len]);
            result.push_str("***");
            let rest = &tail[len..];
            let taken = rest
                .char_indices()
                .take_while(|(_, ch)| !ch.is_whitespace() && *ch != '"' && *ch != '\'')
                .last()
                .map(|(pos, ch)| pos + ch.len_utf8())
                .unwrap_or(0);
            index += len + taken;
        } else {
            let ch_len = tail.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            result.push_str(&tail[..ch_len]);
            index += ch_len;
        }
    }
    result
}

fn retry_after_of(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after)
}

/// Percent-encode one query component (RFC 3986 unreserved set).
pub fn url_encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// -- reconnect policy + event de-duplication ----------------------------------

/// How long the SSE reader keeps trying to re-attach after a drop before it
/// gives up with an actionable error. Attempts reset whenever an event is
/// accepted, so a flapping-but-progressing stream is not penalised.
#[derive(Debug, Clone)]
pub struct ReconnectPolicy {
    pub initial_delay: Duration,
    pub max_delay: Duration,
    pub max_attempts_without_progress: u32,
    pub max_elapsed: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(5),
            max_attempts_without_progress: 12,
            max_elapsed: Duration::from_secs(180),
        }
    }
}

impl ReconnectPolicy {
    pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
        let factor = 1u32.checked_shl(attempt.min(10)).unwrap_or(1024);
        let millis = self
            .initial_delay
            .as_millis()
            .saturating_mul(factor as u128);
        Duration::from_millis(millis.min(self.max_delay.as_millis()) as u64)
    }

    pub fn exhausted(&self, started: Instant, attempts_without_progress: u32) -> bool {
        attempts_without_progress >= self.max_attempts_without_progress
            || started.elapsed() >= self.max_elapsed
    }
}

/// De-duplicates SSE events across reconnects. The daemon stamps every event
/// with a monotonically increasing `id` (its bus sequence) and replays from
/// `Last-Event-ID`, so a numeric id only ever needs "greater than the last
/// one". Non-numeric ids fall back to a bounded seen-set.
#[derive(Debug, Default)]
pub struct EventDedup {
    last_seq: Option<u64>,
    last_id: Option<String>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
}

impl EventDedup {
    /// Returns true when the event is new and should be delivered.
    pub fn accept(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id.map(str::trim).filter(|v| !v.is_empty()) else {
            return true;
        };
        if let Ok(seq) = id.parse::<u64>() {
            return match self.last_seq {
                Some(last) if seq <= last => false,
                _ => {
                    self.last_seq = Some(seq);
                    self.last_id = Some(id.to_string());
                    true
                }
            };
        }
        if self.seen.contains(id) {
            return false;
        }
        self.seen.insert(id.to_string());
        self.seen_order.push_back(id.to_string());
        self.last_id = Some(id.to_string());
        if self.seen.len() > 4096 {
            if let Some(oldest) = self.seen_order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        true
    }

    /// The exact id to send back as `Last-Event-ID` (numeric or not).
    pub fn last_event_id(&self) -> Option<&str> {
        self.last_id.as_deref()
    }
}

// -- desktop daemon -----------------------------------------------------------

pub struct Desktop {
    /// Interior mutability: a desktop restart can re-bind the daemon on a
    /// different port, so a long-lived CLI refreshes the URL from
    /// `~/.haru/daemon.json` before giving up on a dead connection.
    base_url: RwLock<String>,
    /// Interior mutability: the daemon re-mints its token on every desktop
    /// start, so a long-lived CLI can be holding a stale one after a restart.
    token: RwLock<String>,
    worktree: RwLock<Option<String>>,
    /// Source for a rotated token on the same URL: by default
    /// `~/.haru/daemon.json` (only when it names this same `base_url`).
    /// Tests substitute their own.
    token_source: Arc<dyn Fn(&str) -> Option<String> + Send + Sync>,
    /// Source for a full re-bind after a transport failure: (base_url, token)
    /// from `~/.haru/daemon.json`. Tests default it to `None` so a developer
    /// machine's real daemon can never leak into a mock-daemon test.
    rebase_source: Arc<dyn Fn() -> Option<(String, String)> + Send + Sync>,
    reconnect: ReconnectPolicy,
    short: reqwest::Client,
    stream: reqwest::Client,
}

#[derive(Serialize)]
struct DesktopRun<'a> {
    dir: &'a str,
    prompt: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint_url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_key: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<&'a str>,
    fresh: bool,
}

/// Health/auth probe result for `haru doctor` and `connect`.
#[derive(Debug, Clone)]
pub enum Probe {
    Healthy(Value),
    AuthRejected(ApiError),
    Unreachable(ApiError),
    HttpError(ApiError),
}

impl Probe {
    pub fn healthy(&self) -> bool {
        matches!(self, Probe::Healthy(_))
    }

    pub fn error(&self) -> Option<String> {
        match self {
            Probe::Healthy(_) => None,
            Probe::AuthRejected(e) | Probe::Unreachable(e) | Probe::HttpError(e) => {
                Some(e.message.clone())
            }
        }
    }

    pub fn auth_rejected(&self) -> bool {
        matches!(self, Probe::AuthRejected(_))
    }
}

impl Desktop {
    pub fn new(base_url: String, token: String) -> Result<Self, String> {
        let short = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        let stream = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        let base_url = base_url.trim_end_matches('/').to_string();
        let token_source: Arc<dyn Fn(&str) -> Option<String> + Send + Sync> =
            Arc::new(|base_url: &str| {
                let file = DaemonFile::load()?;
                if file.base_url.trim_end_matches('/') == base_url && !file.token.trim().is_empty()
                {
                    Some(file.token)
                } else {
                    None
                }
            });
        let rebase_source: Arc<dyn Fn() -> Option<(String, String)> + Send + Sync> =
            Arc::new(|| {
                let file = DaemonFile::load()?;
                let token = file.token.trim().to_string();
                let base_url = file.base_url.trim().trim_end_matches('/').to_string();
                (!base_url.is_empty() && !token.is_empty()).then_some((base_url, token))
            });
        Ok(Self {
            base_url: RwLock::new(base_url),
            token: RwLock::new(token),
            worktree: RwLock::new(None),
            token_source,
            rebase_source,
            reconnect: ReconnectPolicy::default(),
            short,
            stream,
        })
    }

    pub fn base_url(&self) -> String {
        self.base_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_default()
    }

    pub fn token(&self) -> String {
        self.token.read().map(|t| t.clone()).unwrap_or_default()
    }

    pub fn set_worktree(&self, worktree: Option<String>) {
        let worktree = worktree.and_then(|v| {
            let v = v.trim().to_string();
            (!v.is_empty()).then_some(v)
        });
        if let Ok(mut slot) = self.worktree.write() {
            *slot = worktree;
        }
    }

    /// Swap in the token the daemon file currently advertises (it rotates on
    /// every desktop start). Returns true only when the token changed.
    pub fn refresh_token(&self) -> bool {
        let base_url = self.base_url();
        let Some(fresh) = (self.token_source)(&base_url) else {
            return false;
        };
        let fresh = fresh.trim().to_string();
        if fresh.is_empty() {
            return false;
        }
        match self.token.write() {
            Ok(mut slot) => {
                if *slot == fresh {
                    false
                } else {
                    *slot = fresh;
                    true
                }
            }
            Err(_) => false,
        }
    }

    /// Re-read the daemon endpoint after a desktop restart. The daemon can
    /// re-bind on a different port (the launcher scans 4318..4330) and always
    /// re-mints its token. Returns true when either changed.
    pub fn refresh_endpoint(&self) -> bool {
        let Some((base_url, token)) = (self.rebase_source)() else {
            return false;
        };
        let base_url = base_url.trim_end_matches('/').to_string();
        let token = token.trim().to_string();
        if base_url.is_empty() || token.is_empty() {
            return false;
        }
        let mut changed = false;
        if let Ok(mut slot) = self.base_url.write() {
            if *slot != base_url {
                *slot = base_url;
                changed = true;
            }
        }
        if let Ok(mut slot) = self.token.write() {
            if *slot != token {
                *slot = token;
                changed = true;
            }
        }
        changed
    }

    fn non_empty_field(value: &Option<String>) -> Option<&str> {
        value.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }

    /// One JSON request with classified errors. A transport failure gets one
    /// retry after re-reading the daemon endpoint (a desktop restart may have
    /// moved the port), and a 401 gets one retry after a token refresh: the
    /// auth middleware rejects before the handler runs, so retrying even a
    /// POST cannot duplicate side effects.
    async fn request_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, ApiError> {
        let mut refreshed_auth = false;
        let mut refreshed_endpoint = false;
        loop {
            let token = self.token();
            let mut request = self
                .short
                .request(method.clone(), format!("{}{path}", self.base_url()))
                .bearer_auth(&token);
            if let Some(body) = &body {
                request = request.json(body);
            }
            let response = match request.send().await {
                Ok(response) => response,
                Err(error) => {
                    if !refreshed_endpoint && self.refresh_endpoint() {
                        refreshed_endpoint = true;
                        continue;
                    }
                    return Err(ApiError::transport("request", &error, &[&token]));
                }
            };
            let status = response.status();
            let retry_after = retry_after_of(response.headers());
            let text = response.text().await.unwrap_or_default();
            if status.is_success() {
                if text.trim().is_empty() {
                    return Ok(Value::Null);
                }
                return serde_json::from_str(&text).map_err(|e| {
                    ApiError::new(
                        ApiErrorKind::InvalidResponse,
                        format!("response was not valid JSON ({e})"),
                    )
                });
            }
            let error = classify_http(
                status.as_u16(),
                retry_after,
                &text,
                &[&token, &self.token()],
            );
            if error.kind == ApiErrorKind::AuthExpired && !refreshed_auth {
                refreshed_auth = true;
                if self.refresh_token() || self.refresh_endpoint() {
                    continue;
                }
                refreshed_auth = false;
            }
            return Err(error);
        }
    }

    pub async fn probe(&self) -> Probe {
        let token = self.token();
        match self
            .short
            .get(format!("{}/api/v1/status", self.base_url()))
            .bearer_auth(&token)
            .send()
            .await
        {
            Ok(response) => {
                let status = response.status();
                let retry_after = retry_after_of(response.headers());
                let text = response.text().await.unwrap_or_default();
                if status.is_success() {
                    let value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    Probe::Healthy(value)
                } else {
                    let error = classify_http(status.as_u16(), retry_after, &text, &[&token]);
                    if error.kind == ApiErrorKind::AuthExpired {
                        Probe::AuthRejected(error)
                    } else {
                        Probe::HttpError(error)
                    }
                }
            }
            Err(error) => Probe::Unreachable(ApiError::transport("probe", &error, &[&token])),
        }
    }

    pub async fn healthy(&self) -> bool {
        match self.probe().await {
            Probe::Healthy(_) => true,
            Probe::AuthRejected(_) => {
                self.refresh_token() && matches!(self.probe().await, Probe::Healthy(_))
            }
            _ => false,
        }
    }

    pub async fn status(&self) -> Result<Value, ApiError> {
        self.request_json(reqwest::Method::GET, "/api/v1/status", None)
            .await
    }

    pub async fn threads(&self) -> Result<Value, ApiError> {
        self.request_json(reqwest::Method::GET, "/api/v1/threads", None)
            .await
    }

    pub async fn thread(&self, thread_id: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("/api/v1/threads/{}", url_encode_component(thread_id)),
            None,
        )
        .await
    }

    pub async fn runs(&self) -> Result<Value, ApiError> {
        self.request_json(reqwest::Method::GET, "/api/v1/runs", None)
            .await
    }

    pub async fn queue(&self, dir: Option<&str>) -> Result<Value, ApiError> {
        let path = match dir.map(str::trim).filter(|v| !v.is_empty()) {
            Some(dir) => format!("/api/v1/queue?dir={}", url_encode_component(dir)),
            None => "/api/v1/queue".to_string(),
        };
        self.request_json(reqwest::Method::GET, &path, None).await
    }

    pub async fn cancel_queue(&self, queue_id: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::POST,
            &format!("/api/v1/queue/{}/cancel", url_encode_component(queue_id)),
            Some(Value::Null),
        )
        .await
    }

    pub async fn steer(&self, session_id: &str, message: &str) -> Result<SteerReceipt, ApiError> {
        let value = self
            .request_json(
                reqwest::Method::POST,
                &format!("/api/v1/runs/{}/steer", url_encode_component(session_id)),
                Some(serde_json::json!({ "message": message })),
            )
            .await?;
        Ok(serde_json::from_value(value).unwrap_or_default())
    }

    pub async fn approve_plan(&self, session_id: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::POST,
            &format!(
                "/api/v1/runs/{}/approve-plan",
                url_encode_component(session_id)
            ),
            Some(Value::Null),
        )
        .await
    }

    pub async fn reject_plan(&self, session_id: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::POST,
            &format!(
                "/api/v1/runs/{}/reject-plan",
                url_encode_component(session_id)
            ),
            Some(Value::Null),
        )
        .await
    }

    pub async fn pending_gates(&self, session_id: &str) -> Result<PendingGates, ApiError> {
        let value = self
            .request_json(
                reqwest::Method::GET,
                &format!("/api/v1/runs/{}/pending", url_encode_component(session_id)),
                None,
            )
            .await?;
        Ok(serde_json::from_value(value).unwrap_or_default())
    }

    pub async fn resolve_approval(
        &self,
        session_id: &str,
        approval_id: &str,
        approved: bool,
    ) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::POST,
            &format!(
                "/api/v1/runs/{}/approvals/{}",
                url_encode_component(session_id),
                url_encode_component(approval_id)
            ),
            Some(serde_json::json!({ "approved": approved })),
        )
        .await
    }

    /// The pending question, or `None` when the daemon has nothing waiting
    /// (404 is the empty answer, not an error).
    pub async fn pending_question(
        &self,
        session_id: &str,
    ) -> Result<Option<PendingQuestion>, ApiError> {
        match self
            .request_json(
                reqwest::Method::GET,
                &format!("/api/v1/runs/{}/question", url_encode_component(session_id)),
                None,
            )
            .await
        {
            Ok(value) => Ok(Some(serde_json::from_value(value).unwrap_or_default())),
            Err(error) if error.kind == ApiErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub async fn answer_question(
        &self,
        session_id: &str,
        request: &AnswerRequest,
    ) -> Result<Value, ApiError> {
        let body = serde_json::to_value(request)
            .map_err(|e| ApiError::new(ApiErrorKind::BadRequest, format!("answer: {e}")))?;
        self.request_json(
            reqwest::Method::POST,
            &format!("/api/v1/runs/{}/answer", url_encode_component(session_id)),
            Some(body),
        )
        .await
    }

    pub async fn skills(&self, dir: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("/api/v1/skills?dir={}", url_encode_component(dir)),
            None,
        )
        .await
    }

    pub async fn memory_shared(&self, query: &str, limit: usize) -> Result<Value, ApiError> {
        let limit = limit.clamp(1, 100);
        let path = format!(
            "/api/v1/memory/shared?query={}&limit={limit}",
            url_encode_component(query.trim())
        );
        self.request_json(reqwest::Method::GET, &path, None).await
    }

    async fn start(&self, request: &RunRequest) -> Result<String, String> {
        let worktree = self.worktree.read().ok().and_then(|slot| slot.clone());
        let body = DesktopRun {
            dir: &request.dir,
            prompt: &request.prompt,
            thread_id: Self::non_empty_field(&request.thread_id),
            worktree: worktree.as_deref(),
            provider: Self::non_empty_field(&request.provider),
            model: Self::non_empty_field(&request.model),
            endpoint_url: Self::non_empty_field(&request.endpoint),
            api_key: Self::non_empty_field(&request.api_key),
            mode: Self::non_empty_field(&request.mode),
            fresh: true,
        };
        let body =
            serde_json::to_value(&body).map_err(|e| format!("start run: encode request: {e}"))?;
        let secrets: Vec<&str> = request.api_key.as_deref().into_iter().collect();
        let parsed = self
            .request_json(reqwest::Method::POST, "/api/v1/runs", Some(body))
            .await
            .map_err(|e| redact(&e.message, &secrets))?;
        parsed
            .get("session_id")
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .ok_or_else(|| "start run: daemon response had no session_id".to_string())
    }

    /// Drive one run with the flat renderer contract (the interactive REPL's
    /// printer). Plan/approval events collapse to `Notice` lines.
    async fn run(
        &self,
        request: &RunRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<RunResult, String> {
        let mut adapter = |event: CliEvent| match event.into_stream_event() {
            Some(event) => on_event(event),
            None => true,
        };
        self.run_rich(request, &mut adapter).await
    }

    /// Drive one run keeping plan/approval events typed so a renderer can draw
    /// the cards from `ui`.
    async fn run_rich(
        &self,
        request: &RunRequest,
        on_event: &mut dyn FnMut(CliEvent) -> bool,
    ) -> Result<RunResult, String> {
        let session_id = self.start(request).await?;
        if session_id.starts_with("queued-") {
            on_event(CliEvent::Stream(StreamEvent::Notice(
                "Queued behind a running task for this project. Finish or cancel it in HARU, then retry."
                    .to_string(),
            )));
            return Ok(RunResult {
                status: "queued".to_string(),
                error: None,
                session_id: Some(session_id),
            });
        }
        let mut stream_status = "completed".to_string();
        let mut stream_error: Option<String> = None;
        self.stream_session(&session_id, on_event, &mut stream_status, &mut stream_error)
            .await?;
        // The SSE stream closes on finish/error, but the durable session row is
        // the authority for a run that outlived the connection.
        if let Ok(run) = self.session(&session_id).await {
            if let Some(status) = run.get("status").and_then(|value| value.as_str()) {
                if status == "failed" || is_cancelled_status(status) {
                    stream_status = normalize_status(status);
                }
            }
            if stream_error.is_none() {
                stream_error = run
                    .get("error")
                    .and_then(|value| value.as_str())
                    .map(|message| {
                        let token = self.token();
                        let key = request.api_key.as_deref().unwrap_or("");
                        redact(message, &[&token, key])
                    });
            }
        }
        Ok(RunResult {
            status: stream_status,
            error: stream_error,
            session_id: Some(session_id),
        })
    }

    /// Stream one session with reconnect/resume: every drop re-attaches with
    /// `Last-Event-ID`, events are de-duplicated by bus sequence, and the
    /// durable session row decides whether a closed stream means "finished"
    /// or "reconnect". Ctrl+C aborts the run exactly once and stops reading.
    async fn stream_session(
        &self,
        session_id: &str,
        on_event: &mut dyn FnMut(CliEvent) -> bool,
        status: &mut String,
        error: &mut Option<String>,
    ) -> Result<(), String> {
        let mut dedup = EventDedup::default();
        let mut answered_plans: HashSet<String> = HashSet::new();
        let mut seen_approvals: HashSet<String> = HashSet::new();
        let mut interrupt = Box::pin(tokio::signal::ctrl_c());
        let started = Instant::now();
        let mut attempts_without_progress: u32 = 0;
        let mut refreshed_this_drop = false;

        'reconnect: loop {
            let token = self.token();
            let mut request = self
                .stream
                .get(format!(
                    "{}/api/v1/sessions/{}/events",
                    self.base_url(),
                    url_encode_component(session_id)
                ))
                .bearer_auth(&token)
                .header("Accept", "text/event-stream");
            if let Some(last_id) = dedup.last_event_id() {
                request = request.header("Last-Event-ID", last_id.to_string());
            }
            // Headers must arrive promptly; the body (SSE) is then untimed so
            // a long turn is not cut off, while a hung daemon still reconnects.
            let response = match tokio::time::timeout(Duration::from_secs(30), request.send()).await
            {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => {
                    let api_error = ApiError::transport("stream", &error, &[&token]);
                    // A desktop restart can re-bind the daemon on a new port:
                    // re-read the endpoint once before backing off.
                    if self.refresh_endpoint() {
                        attempts_without_progress = 0;
                        continue 'reconnect;
                    }
                    if self
                        .reconnect_or_stop(
                            session_id,
                            on_event,
                            status,
                            &mut interrupt,
                            started,
                            &mut attempts_without_progress,
                        )
                        .await?
                    {
                        return Ok(());
                    }
                    let _ = api_error;
                    continue 'reconnect;
                }
                Err(_elapsed) => {
                    if self.refresh_endpoint() {
                        attempts_without_progress = 0;
                        continue 'reconnect;
                    }
                    if self
                        .reconnect_or_stop(
                            session_id,
                            on_event,
                            status,
                            &mut interrupt,
                            started,
                            &mut attempts_without_progress,
                        )
                        .await?
                    {
                        return Ok(());
                    }
                    continue 'reconnect;
                }
            };
            if !response.status().is_success() {
                let http_status = response.status();
                let retry_after = retry_after_of(response.headers());
                let text = response.text().await.unwrap_or_default();
                let api_error = classify_http(
                    http_status.as_u16(),
                    retry_after,
                    &text,
                    &[&token, &self.token()],
                );
                if api_error.kind == ApiErrorKind::AuthExpired && !refreshed_this_drop {
                    refreshed_this_drop = true;
                    if self.refresh_token() || self.refresh_endpoint() {
                        continue 'reconnect;
                    }
                    refreshed_this_drop = false;
                }
                let fatal = matches!(
                    api_error.kind,
                    ApiErrorKind::AuthExpired
                        | ApiErrorKind::Forbidden
                        | ApiErrorKind::NotFound
                        | ApiErrorKind::BadRequest
                );
                if fatal {
                    return Err(api_error.message);
                }
                if self
                    .reconnect_or_stop(
                        session_id,
                        on_event,
                        status,
                        &mut interrupt,
                        started,
                        &mut attempts_without_progress,
                    )
                    .await?
                {
                    return Ok(());
                }
                continue 'reconnect;
            }
            refreshed_this_drop = false;

            let mut events = response.bytes_stream().eventsource();
            loop {
                tokio::select! {
                    biased;
                    _ = &mut interrupt => {
                        let _ = self.abort(session_id).await;
                        *status = "cancelled".to_string();
                        on_event(CliEvent::Stream(StreamEvent::Error("stopped".to_string())));
                        return Ok(());
                    }
                    next = events.next() => {
                        let Some(event) = next else {
                            break;
                        };
                        let event = match event {
                            Ok(event) => event,
                            Err(_error) => break,
                        };
                        if !dedup.accept(Some(&event.id)) {
                            continue;
                        }
                        attempts_without_progress = 0;
                        let payload: Value =
                            serde_json::from_str(&event.data).unwrap_or(Value::Null);
                        match map_session_event(&event.event, &payload) {
                            CliEvent::Stream(stream_event) => {
                                if !on_event(CliEvent::Stream(stream_event)) {
                                    // The renderer asked to stop: abort the run so
                                    // no orphan keeps working with nobody reading.
                                    let _ = self.abort(session_id).await;
                                    *status = "cancelled".to_string();
                                    return Ok(());
                                }
                            }
                            CliEvent::Finish(summary) => {
                                *status = "completed".to_string();
                                let _ = on_event(CliEvent::Finish(summary));
                                return Ok(());
                            }
                            CliEvent::Failed(message) => {
                                *status = "failed".to_string();
                                *error = Some(message.clone());
                                let _ = on_event(CliEvent::Failed(message));
                                return Ok(());
                            }
                            CliEvent::Plan { plan_id, goal, steps } => {
                                on_event(CliEvent::Plan { plan_id: plan_id.clone(), goal, steps });
                                // Answered exactly once per plan: the daemon
                                // auto-approves its own API runs, so a settled
                                // gate ("no longer waiting") is success here.
                                if answered_plans.insert(plan_id) {
                                    // Ctrl+C must work while the approval
                                    // request is in flight, not only while
                                    // events are streaming.
                                    let answer = tokio::select! {
                                        biased;
                                        _ = &mut interrupt => None,
                                        answer = self.approve_plan(session_id) => Some(answer),
                                    };
                                    match answer {
                                        None => {
                                            let _ = self.abort(session_id).await;
                                            *status = "cancelled".to_string();
                                            let _ = on_event(CliEvent::Stream(
                                                StreamEvent::Error("stopped".to_string()),
                                            ));
                                            return Ok(());
                                        }
                                        Some(Ok(_)) => {
                                            on_event(CliEvent::Stream(StreamEvent::Notice(
                                                "plan approved".to_string(),
                                            )));
                                        }
                                        Some(Err(api_error))
                                            if plan_already_settled(&api_error) => {}
                                        Some(Err(api_error)) => {
                                            on_event(CliEvent::Stream(StreamEvent::Notice(format!(
                                                "could not approve the plan ({api_error}); it may need Aleph desktop"
                                            ))));
                                        }
                                    }
                                }
                            }
                            CliEvent::ToolApproval {
                                approval_id,
                                sentence,
                            } => {
                                if seen_approvals.insert(approval_id.clone()) {
                                    on_event(CliEvent::ToolApproval {
                                        approval_id,
                                        sentence,
                                    });
                                }
                            }
                            CliEvent::ToolApprovalResolved { approved } => {
                                on_event(CliEvent::ToolApprovalResolved { approved });
                            }
                            CliEvent::Ignore => {}
                        }
                    }
                }
            }
            // The stream ended or broke without a terminal event. The session
            // row is the authority: terminal means done, anything else means
            // re-attach (the daemon replays from Last-Event-ID). Ctrl+C stays
            // live while that lookup is in flight.
            let session_status = tokio::select! {
                biased;
                _ = &mut interrupt => {
                    let _ = self.abort(session_id).await;
                    *status = "cancelled".to_string();
                    let _ = on_event(CliEvent::Stream(StreamEvent::Error("stopped".to_string())));
                    return Ok(());
                }
                result = self.session_status(session_id) => result,
            };
            match session_status {
                Ok(Some(session_status)) if is_terminal_status(&session_status) => {
                    *status = normalize_status(&session_status);
                    return Ok(());
                }
                Ok(_) => {}
                Err(api_error) if api_error.kind == ApiErrorKind::NotFound => {
                    return Err(api_error.message);
                }
                Err(api_error) if api_error.kind == ApiErrorKind::AuthExpired => {
                    if !refreshed_this_drop {
                        refreshed_this_drop = true;
                        if self.refresh_token() || self.refresh_endpoint() {
                            continue 'reconnect;
                        }
                    }
                    return Err(api_error.message);
                }
                Err(_) => {}
            }
            if self
                .reconnect_or_stop(
                    session_id,
                    on_event,
                    status,
                    &mut interrupt,
                    started,
                    &mut attempts_without_progress,
                )
                .await?
            {
                return Ok(());
            }
        }
    }

    /// Sleep with backoff between reconnect attempts; returns true when the
    /// user cancelled (Ctrl+C) and the caller should stop. Also enforces the
    /// reconnect policy by returning an error through the `?` at call sites
    /// when no progress has been made for too long.
    async fn reconnect_or_stop<F>(
        &self,
        session_id: &str,
        on_event: &mut dyn FnMut(CliEvent) -> bool,
        status: &mut String,
        interrupt: &mut std::pin::Pin<Box<F>>,
        started: Instant,
        attempts_without_progress: &mut u32,
    ) -> Result<bool, String>
    where
        F: std::future::Future<Output = std::io::Result<()>>,
    {
        if self
            .reconnect
            .exhausted(started, *attempts_without_progress)
        {
            on_event(CliEvent::Stream(StreamEvent::Notice(
                "stream disconnected; resume the thread to re-attach".to_string(),
            )));
            return Err(format!(
                "stream disconnected repeatedly without progress; resume with `haru resume <thread-id>` or run `haru doctor`"
            ));
        }
        let delay = self.reconnect.delay_for_attempt(*attempts_without_progress);
        *attempts_without_progress += 1;
        on_event(CliEvent::Stream(StreamEvent::Retry {
            attempt: *attempts_without_progress,
            delay_ms: delay.as_millis() as u64,
        }));
        tokio::select! {
            biased;
            _ = &mut *interrupt => {
                let _ = self.abort(session_id).await;
                *status = "cancelled".to_string();
                on_event(CliEvent::Stream(StreamEvent::Error("stopped".to_string())));
                Ok(true)
            }
            _ = tokio::time::sleep(delay) => Ok(false),
        }
    }

    async fn session_status(&self, session_id: &str) -> Result<Option<String>, ApiError> {
        let value = self
            .request_json(
                reqwest::Method::GET,
                &format!("/api/v1/runs/{}", url_encode_component(session_id)),
                None,
            )
            .await?;
        Ok(value
            .get("status")
            .and_then(|v| v.as_str())
            .map(str::to_string))
    }

    async fn session(&self, session_id: &str) -> Result<Value, String> {
        self.request_json(
            reqwest::Method::GET,
            &format!("/api/v1/runs/{}", url_encode_component(session_id)),
            None,
        )
        .await
        .map_err(|e| e.message)
    }

    pub async fn abort(&self, session_id: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::POST,
            &format!("/api/v1/runs/{}/abort", url_encode_component(session_id)),
            Some(Value::Null),
        )
        .await
    }
}

/// One decoded session event. [`StreamEvent`] is the flat renderer contract;
/// plan and tool-approval events keep their typed shape so a renderer can draw
/// a card instead of a `Notice` line.
pub enum CliEvent {
    Stream(StreamEvent),
    Finish(String),
    Failed(String),
    Plan {
        plan_id: String,
        goal: String,
        steps: Vec<String>,
    },
    ToolApproval {
        approval_id: String,
        sentence: String,
    },
    ToolApprovalResolved {
        approved: bool,
    },
    Ignore,
}

impl CliEvent {
    /// Collapse to the flat event the interactive printer renders: plan and
    /// approval become `Notice` lines (it has no card arms), everything else is
    /// unchanged. `None` means "nothing to render".
    pub fn into_stream_event(self) -> Option<StreamEvent> {
        match self {
            CliEvent::Stream(event) => Some(event),
            CliEvent::Finish(summary) => Some(StreamEvent::Finish { summary }),
            CliEvent::Failed(message) => Some(StreamEvent::Error(message)),
            CliEvent::Plan { goal, steps, .. } => Some(StreamEvent::Notice(
                if steps.is_empty() {
                    format!("plan awaiting approval: {goal}")
                } else {
                    format!(
                        "plan awaiting approval: {goal} ({} task{})",
                        steps.len(),
                        if steps.len() == 1 { "" } else { "s" }
                    )
                },
            )),
            CliEvent::ToolApproval { sentence, .. } => Some(StreamEvent::Notice(format!(
                "tool approval needed in Aleph desktop: {sentence} (the daemon API has no endpoint to answer it from the CLI)"
            ))),
            CliEvent::ToolApprovalResolved { approved } => Some(StreamEvent::Notice(format!(
                "tool approval {}",
                if approved { "granted" } else { "denied" }
            ))),
            CliEvent::Ignore => None,
        }
    }
}

/// The plan gate was already settled (auto-approved by the daemon, expired,
/// or the run ended): answering again is a no-op outcome, not an error.
pub fn plan_already_settled(error: &ApiError) -> bool {
    let message = error.message.to_lowercase();
    message.contains("no longer waiting")
        || message.contains("already ended")
        || message.contains("already settled")
        || message.contains("not found") && error.kind == ApiErrorKind::NotFound
}

fn text_field(payload: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = payload.get(*key).and_then(|v| v.as_str()) {
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    String::new()
}

fn map_session_event(name: &str, payload: &Value) -> CliEvent {
    match name {
        "session.text.delta" => CliEvent::Stream(StreamEvent::Text(text_field(payload, &["text"]))),
        "session.tool.started" => {
            let name = text_field(payload, &["name"]);
            let hint = tool_hint(payload.get("input").unwrap_or(&Value::Null));
            CliEvent::Stream(StreamEvent::ToolStart {
                name: if name.is_empty() {
                    "tool".to_string()
                } else {
                    name
                },
                hint,
            })
        }
        "session.tool.success" => CliEvent::Stream(StreamEvent::ToolEnd {
            name: {
                let n = text_field(payload, &["name"]);
                if n.is_empty() {
                    "tool".to_string()
                } else {
                    n
                }
            },
            ok: true,
            error: None,
        }),
        "session.tool.failed" => {
            let message = text_field(payload, &["error", "message"]);
            let first = message.lines().next().unwrap_or("tool failed").to_string();
            CliEvent::Stream(StreamEvent::ToolEnd {
                name: {
                    let n = text_field(payload, &["name"]);
                    if n.is_empty() {
                        "tool".to_string()
                    } else {
                        n
                    }
                },
                ok: false,
                error: Some(if first.is_empty() {
                    "tool failed".to_string()
                } else {
                    first
                }),
            })
        }
        "session.tool.blocked" => CliEvent::Stream(StreamEvent::ToolEnd {
            name: {
                let n = text_field(payload, &["name"]);
                if n.is_empty() {
                    "tool".to_string()
                } else {
                    n
                }
            },
            ok: false,
            error: Some({
                let r = text_field(payload, &["reason", "error"]);
                if r.is_empty() {
                    "blocked".to_string()
                } else {
                    r
                }
            }),
        }),
        "session.verification.failed" => {
            let cycle = payload.get("cycle").and_then(|v| v.as_u64()).unwrap_or(0);
            CliEvent::Stream(StreamEvent::Verification {
                ok: false,
                detail: format!("cycle {cycle}"),
            })
        }
        "session.verification.passed" => CliEvent::Stream(StreamEvent::Verification {
            ok: true,
            detail: "green".to_string(),
        }),
        "session.step.ended" => CliEvent::Stream(StreamEvent::Step {
            tokens: payload.get("tokens").and_then(|v| v.as_u64()).unwrap_or(0),
            tool_calls: payload
                .get("tool_calls")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
        }),
        "session.execution_ledger" => match LedgerProgress::from_payload(payload) {
            Some(progress) => CliEvent::Stream(StreamEvent::Ledger(progress)),
            None => CliEvent::Ignore,
        },
        "session.finish" => CliEvent::Finish(text_field(payload, &["summary", "explanation"])),
        "session.error" => {
            let message = text_field(payload, &["message", "error"]);
            CliEvent::Failed(if message.is_empty() {
                "run failed".to_string()
            } else {
                message
            })
        }
        "session.plan.awaiting" => {
            let goal = text_field(payload, &["goal"]);
            let plan_id = text_field(payload, &["plan_id"]);
            let steps = payload
                .get("tasks")
                .and_then(|v| v.as_array())
                .map(|tasks| {
                    tasks
                        .iter()
                        .enumerate()
                        .map(|(index, task)| {
                            let title = text_field(task, &["title", "step", "description", "goal"]);
                            if title.is_empty() {
                                format!("task {}", index + 1)
                            } else {
                                title
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            CliEvent::Plan {
                plan_id: if plan_id.is_empty() {
                    goal.clone()
                } else {
                    plan_id
                },
                goal,
                steps,
            }
        }
        "session.plan.approved" => {
            CliEvent::Stream(StreamEvent::Notice("plan approved".to_string()))
        }
        "session.plan.rejected" => {
            CliEvent::Stream(StreamEvent::Notice("plan rejected".to_string()))
        }
        "session.plan.expired" => CliEvent::Stream(StreamEvent::Notice(
            "plan approval expired; resend the prompt to re-plan".to_string(),
        )),
        "session.tool.approval_pending" | "agent-stream:tool_approval_pending" => {
            let approval_id = text_field(payload, &["approval_id"]);
            let sentence = text_field(payload, &["sentence"]);
            let sentence = if !sentence.is_empty() {
                sentence
            } else {
                let tool = text_field(payload, &["tool"]);
                let resource = text_field(payload, &["resource"]);
                format!("{tool} ({resource})").trim().to_string()
            };
            CliEvent::ToolApproval {
                approval_id,
                sentence,
            }
        }
        "session.tool.approval_resolved" | "agent-stream:tool_approval_resolved" => {
            CliEvent::ToolApprovalResolved {
                approved: payload
                    .get("approved")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            }
        }
        "session.steer.delivered" => {
            CliEvent::Stream(StreamEvent::Notice("steer delivered".to_string()))
        }
        "session.steer.queued" => CliEvent::Stream(StreamEvent::Notice("steer queued".to_string())),
        "session.steer.undelivered" => CliEvent::Stream(StreamEvent::Notice(
            "steer not delivered: the run had already stopped".to_string(),
        )),
        "session.notice" => {
            let message = truncate_chars(&text_field(payload, &["message", "text", "notice"]), 240);
            if message.is_empty() {
                CliEvent::Ignore
            } else {
                CliEvent::Stream(StreamEvent::Notice(message))
            }
        }
        // Reasoning deltas, text-ended (full text already streamed), step
        // starts and context snapshots are not terminal chrome.
        _ => CliEvent::Ignore,
    }
}

// -- remote headless server ---------------------------------------------------

pub struct Remote {
    pub base_url: String,
    pub token: String,
    short: reqwest::Client,
    stream: reqwest::Client,
    reconnect: ReconnectPolicy,
    /// A local server is a writable agent by default, like the desktop.
    local: bool,
}

#[derive(Serialize)]
struct RemoteTask<'a> {
    kind: &'a str,
    goal: &'a str,
    dir: &'a str,
    apply: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
}

#[derive(Deserialize)]
struct TaskEvent {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    message: String,
}

impl Remote {
    pub fn new(base_url: String, token: String) -> Result<Self, String> {
        let short = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        let stream = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
            short,
            stream,
            reconnect: ReconnectPolicy::default(),
            local: false,
        })
    }

    /// Start the detached background worker next to the CLI when the desktop
    /// is absent. It uses the provider from `~/.haru/cli.toml`, is writable
    /// like the desktop harness, and **outlives this process**: a run keeps
    /// going after the CLI exits and is reused on the next invocation.
    pub async fn spawn_local(config: &GlobalConfig) -> Result<Self, String> {
        let owned = config.clone();
        let file = tokio::task::spawn_blocking(move || crate::background::ensure_started(&owned))
            .await
            .map_err(|e| format!("background runner: {e}"))??;
        let mut remote = Self::new(file.base_url, file.token)?;
        remote.local = true;
        Ok(remote)
    }

    pub async fn healthy(&self) -> bool {
        matches!(self.probe().await, Probe::Healthy(_))
    }

    /// `/health` reachable? (Public on both backends, so this says nothing
    /// about whether the token is accepted — see `authenticated`.)
    pub async fn probe(&self) -> Probe {
        match self
            .short
            .get(format!("{}/health", self.base_url))
            .send()
            .await
        {
            Ok(response) => {
                let status = response.status();
                let retry_after = retry_after_of(response.headers());
                let text = response.text().await.unwrap_or_default();
                if status.is_success() {
                    Probe::Healthy(serde_json::from_str(&text).unwrap_or(Value::Null))
                } else {
                    Probe::HttpError(classify_http(
                        status.as_u16(),
                        retry_after,
                        &text,
                        &[&self.token],
                    ))
                }
            }
            Err(error) => Probe::Unreachable(ApiError::transport("probe", &error, &[&self.token])),
        }
    }

    /// Does the configured token pass auth? `/v1/models` is the cheapest
    /// authenticated route the headless server exposes.
    pub async fn authenticated(&self) -> Option<bool> {
        let response = self
            .short
            .get(format!("{}/v1/models", self.base_url))
            .bearer_auth(&self.token)
            .send()
            .await
            .ok()?;
        Some(response.status().is_success())
    }

    /// One object for `haru status` on the headless server: public health plus
    /// whether the configured token is accepted.
    pub async fn status(&self) -> Result<Value, ApiError> {
        let health = match self.probe().await {
            Probe::Healthy(value) => value,
            Probe::AuthRejected(error) | Probe::Unreachable(error) | Probe::HttpError(error) => {
                return Err(error)
            }
        };
        Ok(serde_json::json!({
            "ok": true,
            "backend": "server",
            "url": self.base_url,
            "authenticated": self.authenticated().await,
            "health": health,
        }))
    }

    async fn request_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, ApiError> {
        let mut request = self
            .short
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(&self.token);
        if let Some(body) = &body {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| ApiError::transport("request", &e, &[&self.token]))?;
        let status = response.status();
        let retry_after = retry_after_of(response.headers());
        let text = response.text().await.unwrap_or_default();
        if status.is_success() {
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_str(&text).map_err(|e| {
                ApiError::new(
                    ApiErrorKind::InvalidResponse,
                    format!("response was not valid JSON ({e})"),
                )
            });
        }
        let error = classify_http(status.as_u16(), retry_after, &text, &[&self.token]);
        Err(match error.kind {
            ApiErrorKind::AuthExpired | ApiErrorKind::Forbidden => {
                error.context("remote server: verify [remote] token or HARU_SERVER_TOKEN")
            }
            _ => error,
        })
    }

    async fn run(
        &self,
        request: &RunRequest,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<RunResult, String> {
        let kind = request.kind.as_deref().unwrap_or("edit");
        let body = RemoteTask {
            kind,
            goal: &request.prompt,
            dir: &request.dir,
            apply: request.apply || self.local,
            model: Self::non_empty_field(&request.model),
        };
        let body =
            serde_json::to_value(&body).map_err(|e| format!("create task: encode request: {e}"))?;
        let parsed = self
            .request_json(reqwest::Method::POST, "/v1/tasks", Some(body))
            .await
            .map_err(|e| e.message)?;
        let task_id = parsed
            .get("id")
            .and_then(|value| value.as_str())
            .ok_or_else(|| "create task: server response had no task id".to_string())?
            .to_string();

        on_event(StreamEvent::Notice(format!(
            "task {task_id} · {kind} · running"
        )));
        let result = self
            .stream_task(&task_id, on_event)
            .await
            .unwrap_or_else(|error| error);
        let view = self.task(&task_id).await.unwrap_or(Value::Null);
        let final_status = normalize_status(
            view.get("status")
                .and_then(|value| value.as_str())
                .unwrap_or(&result),
        );
        let summary = view
            .get("summary")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        let error = view
            .get("error")
            .and_then(|value| value.as_str())
            .map(|message| redact(message, &[&self.token]));
        if !summary.is_empty() {
            let _ = on_event(StreamEvent::Finish { summary });
        }
        if let Some(error) = &error {
            let _ = on_event(StreamEvent::Error(error.clone()));
        }
        Ok(RunResult {
            status: final_status,
            error,
            session_id: Some(task_id),
        })
    }

    fn non_empty_field(value: &Option<String>) -> Option<&str> {
        value.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }

    /// Stream a remote task. `haru-server` stamps each SSE event with its task
    /// sequence and honors `Last-Event-ID`, so a reconnect resumes exactly
    /// where the stream dropped; a legacy server that stamps no ids still
    /// replays everything and is de-duplicated positionally. The task row
    /// decides terminal-vs-reconnect, and Ctrl+C cancels the task once.
    async fn stream_task(
        &self,
        task_id: &str,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<String, String> {
        let mut dedup = EventDedup::default();
        let mut interrupt = Box::pin(tokio::signal::ctrl_c());
        let started = Instant::now();
        let mut attempts_without_progress: u32 = 0;
        let mut raw_seen: usize = 0;

        'reconnect: loop {
            let mut request = self
                .stream
                .get(format!(
                    "{}/v1/tasks/{}/events",
                    self.base_url,
                    url_encode_component(task_id)
                ))
                .bearer_auth(&self.token)
                .header("Accept", "text/event-stream");
            if let Some(last_id) = dedup.last_event_id() {
                request = request.header("Last-Event-ID", last_id.to_string());
            }
            let response = match tokio::time::timeout(Duration::from_secs(30), request.send()).await
            {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => {
                    let api_error = ApiError::transport("stream", &error, &[&self.token]);
                    if self
                        .task_reconnect_or_stop(
                            task_id,
                            on_event,
                            &mut interrupt,
                            started,
                            &mut attempts_without_progress,
                        )
                        .await?
                    {
                        return Ok("cancelled".to_string());
                    }
                    let _ = api_error;
                    continue 'reconnect;
                }
                Err(_elapsed) => {
                    if self
                        .task_reconnect_or_stop(
                            task_id,
                            on_event,
                            &mut interrupt,
                            started,
                            &mut attempts_without_progress,
                        )
                        .await?
                    {
                        return Ok("cancelled".to_string());
                    }
                    continue 'reconnect;
                }
            };
            if !response.status().is_success() {
                let http_status = response.status();
                let retry_after = retry_after_of(response.headers());
                let text = response.text().await.unwrap_or_default();
                let api_error =
                    classify_http(http_status.as_u16(), retry_after, &text, &[&self.token]);
                let fatal = matches!(
                    api_error.kind,
                    ApiErrorKind::AuthExpired
                        | ApiErrorKind::Forbidden
                        | ApiErrorKind::NotFound
                        | ApiErrorKind::BadRequest
                );
                if fatal {
                    return Err(
                        if matches!(
                            api_error.kind,
                            ApiErrorKind::AuthExpired | ApiErrorKind::Forbidden
                        ) {
                            api_error
                                .context(
                                    "remote server: verify [remote] token or HARU_SERVER_TOKEN",
                                )
                                .message
                        } else {
                            api_error.message
                        },
                    );
                }
                if self
                    .task_reconnect_or_stop(
                        task_id,
                        on_event,
                        &mut interrupt,
                        started,
                        &mut attempts_without_progress,
                    )
                    .await?
                {
                    return Ok("cancelled".to_string());
                }
                continue 'reconnect;
            }

            let mut events = response.bytes_stream().eventsource();
            // With id-stamped events the server resumes from Last-Event-ID;
            // without them we skip what earlier connections already consumed.
            let mut skip = if dedup.last_event_id().is_some() {
                0
            } else {
                raw_seen
            };
            loop {
                tokio::select! {
                    biased;
                    _ = &mut interrupt => {
                        let _ = self.abort(task_id).await;
                        let _ = on_event(StreamEvent::Error("stopped".to_string()));
                        return Ok("cancelled".to_string());
                    }
                    next = events.next() => {
                        let Some(event) = next else {
                            break;
                        };
                        let event = match event {
                            Ok(event) => event,
                            Err(_) => break,
                        };
                        if skip > 0 {
                            skip -= 1;
                            raw_seen += 1;
                            continue;
                        }
                        if !event.id.trim().is_empty() && !dedup.accept(Some(&event.id)) {
                            continue;
                        }
                        raw_seen += 1;
                        attempts_without_progress = 0;
                        let payload: TaskEvent =
                            serde_json::from_str(&event.data).unwrap_or(TaskEvent {
                                kind: String::new(),
                                message: String::new(),
                            });
                        match payload.kind.as_str() {
                            "tool" => {
                                let mut parts = payload.message.splitn(2, ' ');
                                let name = parts.next().unwrap_or("tool").to_string();
                                let rest = parts.next().unwrap_or("");
                                let ok = rest != "error";
                                if !on_event(StreamEvent::ToolEnd {
                                    name,
                                    ok,
                                    error: (!ok).then(|| rest.to_string()),
                                }) {
                                    let _ = self.abort(task_id).await;
                                    return Ok("cancelled".to_string());
                                }
                            }
                            "turn" => {
                                if !on_event(StreamEvent::Notice(payload.message.clone())) {
                                    let _ = self.abort(task_id).await;
                                    return Ok("cancelled".to_string());
                                }
                            }
                            "checkpoint" => {
                                if !on_event(StreamEvent::Notice(format!("checkpoint {}", payload.message))) {
                                    let _ = self.abort(task_id).await;
                                    return Ok("cancelled".to_string());
                                }
                            }
                            "error" => {
                                let _ = on_event(StreamEvent::Error(payload.message.clone()));
                            }
                            "done" => {
                                let status = if payload.message.is_empty() {
                                    "completed".to_string()
                                } else {
                                    normalize_status(&payload.message)
                                };
                                return Ok(status);
                            }
                            _ => {}
                        }
                        if payload.message == "finished" {
                            return Ok("completed".to_string());
                        }
                    }
                }
            }
            // Stream closed without a terminal event: ask the task row.
            match self.task(task_id).await {
                Ok(view) => {
                    if let Some(task_status) = view.get("status").and_then(|v| v.as_str()) {
                        if is_terminal_status(task_status) {
                            return Ok(normalize_status(task_status));
                        }
                    }
                }
                Err(api_error) if api_error.kind == ApiErrorKind::NotFound => {
                    return Err(api_error.message);
                }
                Err(_) => {}
            }
            if self
                .task_reconnect_or_stop(
                    task_id,
                    on_event,
                    &mut interrupt,
                    started,
                    &mut attempts_without_progress,
                )
                .await?
            {
                return Ok("cancelled".to_string());
            }
        }
    }

    async fn task_reconnect_or_stop<F>(
        &self,
        task_id: &str,
        on_event: &mut dyn FnMut(StreamEvent) -> bool,
        interrupt: &mut std::pin::Pin<Box<F>>,
        started: Instant,
        attempts_without_progress: &mut u32,
    ) -> Result<bool, String>
    where
        F: std::future::Future<Output = std::io::Result<()>>,
    {
        if self
            .reconnect
            .exhausted(started, *attempts_without_progress)
        {
            return Err(format!(
                "stream disconnected repeatedly without progress; check the task with `haru doctor` or resubmit it"
            ));
        }
        let delay = self.reconnect.delay_for_attempt(*attempts_without_progress);
        *attempts_without_progress += 1;
        let _ = on_event(StreamEvent::Retry {
            attempt: *attempts_without_progress,
            delay_ms: delay.as_millis() as u64,
        });
        tokio::select! {
            biased;
            _ = &mut *interrupt => {
                let _ = self.abort(task_id).await;
                let _ = on_event(StreamEvent::Error("stopped".to_string()));
                Ok(true)
            }
            _ = tokio::time::sleep(delay) => Ok(false),
        }
    }

    async fn task(&self, task_id: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("/v1/tasks/{}", url_encode_component(task_id)),
            None,
        )
        .await
    }

    /// Every task the headless server knows, newest first.
    pub async fn tasks(&self) -> Result<Value, ApiError> {
        self.request_json(reqwest::Method::GET, "/v1/tasks", None)
            .await
    }

    /// The Markdown report a task wrote (`--artifact-out` on the server).
    pub async fn task_artifact(&self, task_id: &str) -> Result<String, ApiError> {
        self.request_text(&format!(
            "/v1/tasks/{}/artifact",
            url_encode_component(task_id)
        ))
        .await
    }

    /// The unified diff of everything the task wrote, from its checkpoint.
    pub async fn task_diff(&self, task_id: &str) -> Result<String, ApiError> {
        self.request_text(&format!("/v1/tasks/{}/diff", url_encode_component(task_id)))
            .await
    }

    /// A plain-text response (`text/markdown` artifact, unified diff) with the
    /// same error classification as JSON calls.
    async fn request_text(&self, path: &str) -> Result<String, ApiError> {
        let response = self
            .short
            .get(format!("{}{path}", self.base_url))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| ApiError::transport("request", &e, &[&self.token]))?;
        let status = response.status();
        let retry_after = retry_after_of(response.headers());
        let text = response.text().await.unwrap_or_default();
        if status.is_success() {
            return Ok(text);
        }
        let error = classify_http(status.as_u16(), retry_after, &text, &[&self.token]);
        Err(match error.kind {
            ApiErrorKind::AuthExpired | ApiErrorKind::Forbidden => {
                error.context("remote server: verify [remote] token or HARU_SERVER_TOKEN")
            }
            _ => error,
        })
    }

    pub async fn abort(&self, task_id: &str) -> Result<Value, ApiError> {
        self.request_json(
            reqwest::Method::POST,
            &format!("/v1/tasks/{}/cancel", url_encode_component(task_id)),
            Some(Value::Null),
        )
        .await
    }
}

// -- discovery ----------------------------------------------------------------

pub struct ConnectOptions {
    pub force_remote: bool,
    pub force_local: bool,
    pub server: Option<String>,
    pub token: Option<String>,
}

/// Resolve the backend:
/// 1. explicit `--server`, or `[remote] url` when not `--local` → remote;
/// 2. a healthy desktop daemon → desktop;
/// 3. auto-launch the desktop binary and wait for `~/.haru/daemon.json`;
/// 4. a configured remote as the fallback.
pub async fn connect(config: &GlobalConfig, options: &ConnectOptions) -> Result<Backend, String> {
    if options.force_remote {
        let url = options
            .server
            .clone()
            .or_else(|| non_empty(&config.remote.url))
            .ok_or_else(|| {
                "no remote URL: pass --server or set [remote] url in ~/.haru/cli.toml".to_string()
            })?;
        let token = options
            .token
            .clone()
            .or_else(|| non_empty(&config.remote.token))
            .or_else(|| std::env::var("HARU_SERVER_TOKEN").ok())
            .ok_or_else(|| "no remote token: pass --token or set [remote] token".to_string())?;
        return Ok(Backend::Remote(Remote::new(url, token)?));
    }

    if !options.force_local {
        let explicit_server = options.server.clone().and_then(|v| non_empty(&v));
        if let Some(url) = explicit_server
            .clone()
            .or_else(|| non_empty(&config.remote.url))
            .or_else(|| {
                std::env::var("HARU_SERVER_URL")
                    .ok()
                    .and_then(|v| non_empty(&v))
            })
        {
            let token = options
                .token
                .clone()
                .or_else(|| non_empty(&config.remote.token))
                .or_else(|| std::env::var("HARU_SERVER_TOKEN").ok())
                .unwrap_or_default();
            if !token.is_empty() {
                let remote = Remote::new(url.clone(), token)?;
                if remote.healthy().await {
                    if remote.authenticated().await != Some(false) {
                        return Ok(Backend::Remote(remote));
                    }
                    if explicit_server.is_some() {
                        return Err(format!(
                            "remote server at {url} rejected the token; pass --token or set HARU_SERVER_TOKEN"
                        ));
                    }
                } else if explicit_server.is_some() {
                    // An explicitly named server must not silently fall back to
                    // a different backend than the user asked for.
                    return Err(format!(
                        "remote server at {url} is not reachable; run `haru doctor` — or drop --server to use the desktop"
                    ));
                }
                // A configured remote that is down does not block the desktop.
            } else if explicit_server.is_some() {
                return Err(
                    "no remote token: pass --token, set [remote] token, or export HARU_SERVER_TOKEN"
                        .to_string(),
                );
            }
        }
    }

    if let Some(file) = DaemonFile::load() {
        let desktop = Desktop::new(file.base_url.clone(), file.token.clone())?;
        if desktop.healthy().await {
            return Ok(Backend::Desktop(desktop));
        }
        // `healthy()` already retries once after a token refresh; a probe
        // that says "auth rejected" with no rotation available is reported
        // by the final not-reachable error below via `haru doctor`.
    }

    if let Some(url) = non_empty(&config.daemon.url) {
        if let Some(file) = DaemonFile::load() {
            let desktop = Desktop::new(url, file.token)?;
            if desktop.healthy().await {
                return Ok(Backend::Desktop(desktop));
            }
        }
    }

    // A detached background worker (`haru background start`) is the durable
    // local backend: it keeps running when the desktop and the CLI are closed,
    // so it is preferred over auto-launching the desktop.
    if let Some(file) = tokio::task::spawn_blocking(crate::background::running)
        .await
        .ok()
        .flatten()
    {
        let mut remote = Remote::new(file.base_url, file.token)?;
        remote.local = true;
        return Ok(Backend::Remote(remote));
    }

    if !options.force_local {
        if let Some(exe) = find_desktop() {
            eprintln!("starting Aleph desktop… ({})", exe.display());
            let _ = std::process::Command::new(&exe).spawn();
            if let Some(desktop) = wait_for_desktop(Duration::from_secs(30)).await {
                return Ok(desktop);
            }
        }
    }

    if let Some(url) = non_empty(&config.remote.url) {
        let token = non_empty(&config.remote.token).unwrap_or_default();
        if !token.is_empty() {
            let remote = Remote::new(url, token)?;
            if remote.healthy().await && remote.authenticated().await != Some(false) {
                return Ok(Backend::Remote(remote));
            }
        }
    }

    if config.is_connected() {
        eprintln!("desktop not reachable; starting the background runner…");
        match Remote::spawn_local(config).await {
            Ok(remote) => return Ok(Backend::Remote(remote)),
            Err(error) => {
                return Err(format!(
                "{error}\nThe desktop is also unavailable. Run `haru connect` or open Aleph once."
            ))
            }
        }
    }

    Err(
        "HARU is not reachable. Open the desktop app once (it hosts the agent loop) or run \
         `haru connect`, then retry."
            .to_string(),
    )
}

async fn wait_for_desktop(timeout: Duration) -> Option<Backend> {
    let started = Instant::now();
    while started.elapsed() < timeout {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Some(file) = DaemonFile::load() {
            if let Ok(desktop) = Desktop::new(file.base_url, file.token) {
                if desktop.healthy().await {
                    return Some(Backend::Desktop(desktop));
                }
            }
        }
    }
    None
}

pub fn find_desktop() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("HARU_DESKTOP") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let current = std::env::current_exe().ok()?;
    let dir = current.parent()?;
    for name in ["haru.exe", "haru"] {
        let sibling = dir.join(name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    // Dev checkout: target/debug/haru-cli.exe → target/debug/haru.exe
    // already covered by the sibling; this is for a bin/ install.
    if let Some(parent) = dir.parent() {
        let candidate = parent.join("haru.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let local = std::env::var("LOCALAPPDATA").ok().map(|base| {
        PathBuf::from(base)
            .join("Programs")
            .join("HARU")
            .join("haru.exe")
    });
    let program_files = std::env::var("PROGRAMFILES")
        .ok()
        .map(|base| PathBuf::from(base).join("HARU").join("haru.exe"));
    local
        .into_iter()
        .chain(program_files)
        .find(|path| path.is_file())
}

pub fn find_server() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("HARU_SERVER_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let current = std::env::current_exe().ok()?;
    let dir = current.parent()?;
    for name in ["haru-server.exe", "haru-server"] {
        let sibling = dir.join(name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let local = std::env::var("LOCALAPPDATA").ok().map(|base| {
        PathBuf::from(base)
            .join("HARU")
            .join("bin")
            .join("haru-server.exe")
    });
    let program_files = std::env::var("PROGRAMFILES")
        .ok()
        .map(|base| PathBuf::from(base).join("HARU").join("haru-server.exe"));
    local
        .into_iter()
        .chain(program_files)
        .find(|path| path.is_file())
}

pub fn non_empty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Parameters for running a single short-lived task directly through
/// `haru-server run` without spawning a background daemon or opening desktop.
pub struct StandaloneRunArgs {
    pub kind: String,
    pub goal: String,
    pub dir: String,
    pub apply: bool,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub verify: Option<String>,
    pub repo_url: Option<String>,
    pub git_ref: Option<String>,
    pub artifact_out: Option<String>,
    pub diff_out: Option<String>,
    pub json: bool,
}

/// Run one ephemeral PR/bug/edit task in-process via `haru-server run` (no daemon).
pub fn run_standalone_once(config: &GlobalConfig, args: &StandaloneRunArgs) -> Result<i32, String> {
    let server = find_server().ok_or_else(|| {
        "haru-server binary was not found next to haru-cli. Run scripts/install-cli.ps1 or build `cargo build -p haru-server`."
            .to_string()
    })?;

    let mut cmd = std::process::Command::new(&server);
    cmd.arg("run")
        .arg("--kind")
        .arg(&args.kind)
        .arg("--dir")
        .arg(&args.dir)
        .arg("--goal")
        .arg(&args.goal);
    if args.apply {
        cmd.arg("--apply");
    }
    let model = args
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let trimmed = config.provider.model.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        });
    if let Some(model) = model {
        cmd.arg("--model").arg(model);
    }
    if let Some(verify) = &args.verify {
        cmd.arg("--verify").arg(verify);
    }
    if let Some(repo_url) = &args.repo_url {
        cmd.arg("--repo-url").arg(repo_url);
    }
    if let Some(git_ref) = &args.git_ref {
        cmd.arg("--ref").arg(git_ref);
    }
    if let Some(artifact_out) = &args.artifact_out {
        cmd.arg("--artifact-out").arg(artifact_out);
    }
    if let Some(diff_out) = &args.diff_out {
        cmd.arg("--diff-out").arg(diff_out);
    }
    if args.json {
        cmd.arg("--json");
    }

    if let Some(provider_id) = args.provider.as_deref() {
        if !provider_id.eq_ignore_ascii_case(&config.provider.id)
            && !config.provider.endpoint.trim().is_empty()
        {
            cmd.env("HARU_PROVIDER_ENDPOINT", &config.provider.endpoint);
        }
    }
    if !config.provider.endpoint.trim().is_empty() {
        cmd.env("HARU_PROVIDER_ENDPOINT", &config.provider.endpoint);
    }
    if let Some(key) = config.resolved_api_key() {
        cmd.env("HARU_PROVIDER_KEY", key);
    }
    if config.provider.id.eq_ignore_ascii_case("anthropic")
        && std::env::var("HARU_PROVIDER_KEY").is_err()
        && std::env::var("OPENAI_API_KEY").is_err()
    {
        return Err(
            "standalone mode uses OpenAI-compatible endpoints (opencode-go, openai, deepseek, openrouter, custom); configure one with `haru connect`."
                .to_string(),
        );
    }

    let status = cmd
        .status()
        .map_err(|e| format!("failed to launch {}: {e}", server.display()))?;
    Ok(status.code().unwrap_or(1))
}

/// Whether the desktop daemon currently answers a local `/health` probe.
pub async fn desktop_reachable() -> bool {
    if let Some(file) = DaemonFile::load() {
        if let Ok(desktop) = Desktop::new(file.base_url, file.token) {
            return desktop.healthy().await;
        }
    }
    false
}

#[cfg(test)]
fn error_from_body(text: &str, status: u16) -> String {
    classify_http(status, None, text, &[]).message
}

// -- machine-readable one-shot runs -------------------------------------------

/// One stream event as a JSON object (JSON-lines contract for `--json`).
pub fn stream_event_json(event: &StreamEvent) -> Value {
    match event {
        StreamEvent::Text(text) => serde_json::json!({ "event": "text", "text": text }),
        StreamEvent::ToolStart { name, hint } => {
            serde_json::json!({ "event": "tool_started", "name": name, "hint": hint })
        }
        StreamEvent::ToolEnd { name, ok, error } => {
            serde_json::json!({ "event": "tool_ended", "name": name, "ok": ok, "error": error })
        }
        StreamEvent::Verification { ok, detail } => {
            serde_json::json!({ "event": "verification", "ok": ok, "detail": detail })
        }
        StreamEvent::Step { tokens, tool_calls } => {
            serde_json::json!({ "event": "step", "tokens": tokens, "tool_calls": tool_calls })
        }
        StreamEvent::Ledger(progress) => serde_json::json!({
            "event": "ledger",
            "open": progress.open,
            "accepted": progress.accepted,
            "evidence": progress.evidence,
            "failures": progress.failures,
        }),
        StreamEvent::Retry { attempt, delay_ms } => {
            serde_json::json!({ "event": "retry", "attempt": attempt, "delay_ms": delay_ms })
        }
        StreamEvent::Finish { summary } => {
            serde_json::json!({ "event": "finish", "summary": summary })
        }
        StreamEvent::Error(message) => {
            serde_json::json!({ "event": "error", "error": message })
        }
        StreamEvent::Notice(message) => {
            serde_json::json!({ "event": "notice", "message": message })
        }
    }
}

/// Drive one run writing JSON lines to `out`; returns the process exit code
/// (0 / 130 / 1). Every line parses on its own, and the final line is always
/// `{"event":"result",...}` — including on failure, so scripts never have to
/// guess whether the stream ended cleanly.
pub async fn run_once_json(
    backend: &Backend,
    request: &RunRequest,
    out: &mut dyn std::io::Write,
) -> i32 {
    let write_line = |out: &mut dyn std::io::Write, value: &Value| {
        let _ = writeln!(out, "{value}");
        let _ = out.flush();
    };
    let result = backend
        .run(request, &mut |event| {
            write_line(out, &stream_event_json(&event));
            true
        })
        .await;
    match result {
        Ok(run) => {
            write_line(
                out,
                &serde_json::json!({
                    "event": "result",
                    "status": run.status,
                    "error": run.error,
                    "session_id": run.session_id,
                }),
            );
            run.exit_code()
        }
        Err(error) => {
            write_line(
                out,
                &serde_json::json!({ "event": "error", "error": error }),
            );
            write_line(
                out,
                &serde_json::json!({
                    "event": "result",
                    "status": "failed",
                    "error": error,
                    "session_id": null,
                }),
            );
            EXIT_FAILURE
        }
    }
}

/// Drive one run with human rendering for the one-shot path (`haru "prompt"`,
/// `haru resume <thread> "prompt"`), returning the process exit code. Unlike
/// the interactive printer it keeps plan/approval events typed and draws the
/// `ui` cards, and it needs no TTY, no rustyline and no live status line.
pub async fn run_once_human(backend: &Backend, request: &RunRequest) -> i32 {
    let palette = crate::ui::palette();
    let width = crate::ui::width();
    let model_label = match (request.provider.as_deref(), request.model.as_deref()) {
        (Some(provider), Some(model)) => format!("{provider} / {model}"),
        (Some(value), None) | (None, Some(value)) => value.to_string(),
        (None, None) => "desktop default".to_string(),
    };
    let thread = request.thread_id.as_deref().unwrap_or("one-shot");
    crate::ui::header(&model_label, &request.dir, &backend.label(), thread);
    let mut markdown = crate::ui::MarkdownStream::new(palette, width);
    let mut partial_since: Option<Instant> = None;
    let mut any_text = false;
    let mut summary = String::new();
    let started = Instant::now();
    let mut turns = 0u64;
    let mut tool_calls = 0u64;
    let mut tool_events = 0u64;
    let mut tokens = 0u64;

    fn print_lines(lines: &[String]) {
        use std::io::Write as _;
        let mut out = std::io::stdout();
        for line in lines {
            let _ = writeln!(out, "{line}");
        }
        let _ = out.flush();
    }

    fn flush_markdown(markdown: &mut crate::ui::MarkdownStream) {
        let lines = markdown.finish();
        print_lines(&lines);
    }

    let result = backend
        .run_rich(request, &mut |event| {
            match event {
                CliEvent::Stream(StreamEvent::Text(text)) => {
                    if text.is_empty() {
                        return true;
                    }
                    any_text = true;
                    print_lines(&markdown.push_chunk(&text));
                    // Same 120ms rule as the interactive printer: fast lines
                    // keep full Markdown styling, a slow partial line is
                    // flushed plain so a long answer still shows progress.
                    if markdown.has_partial() {
                        let since = *partial_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_millis(120) {
                            if let Some(partial) = markdown.take_partial() {
                                print_lines(&[partial]);
                            }
                            partial_since = Some(Instant::now());
                        }
                    } else {
                        partial_since = None;
                    }
                }
                CliEvent::Stream(StreamEvent::ToolStart { name, hint }) => {
                    flush_markdown(&mut markdown);
                    println!("{}", crate::ui::tool_line(&name, &hint, None, palette));
                }
                CliEvent::Stream(StreamEvent::ToolEnd { name, ok, error }) => {
                    flush_markdown(&mut markdown);
                    tool_events += 1;
                    println!("{}", crate::ui::tool_line(&name, "", Some(ok), palette));
                    if let Some(error) = error {
                        println!("    {}", palette.dim(error));
                    }
                }
                CliEvent::Stream(StreamEvent::Verification { ok, detail }) => {
                    flush_markdown(&mut markdown);
                    println!("{}", crate::ui::verify_line(ok, &detail, palette));
                }
                CliEvent::Stream(StreamEvent::Step {
                    tokens: step_tokens,
                    tool_calls: step_tools,
                }) => {
                    turns += 1;
                    tokens = tokens.max(step_tokens);
                    tool_calls = tool_calls.max(step_tools);
                }
                CliEvent::Stream(StreamEvent::Ledger(progress)) => {
                    flush_markdown(&mut markdown);
                    println!("{}", crate::ui::note_line(&progress.line(), palette));
                }
                CliEvent::Stream(StreamEvent::Retry { attempt, delay_ms }) => {
                    flush_markdown(&mut markdown);
                    println!(
                        "{}",
                        crate::ui::note_line(
                            &format!(
                                "stream dropped · retrying in {:.1}s (attempt {attempt})",
                                delay_ms as f64 / 1000.0
                            ),
                            palette
                        )
                    );
                }
                CliEvent::Stream(StreamEvent::Finish {
                    summary: finish_summary,
                }) => {
                    summary = finish_summary;
                }
                CliEvent::Stream(StreamEvent::Error(message)) => {
                    flush_markdown(&mut markdown);
                    if message == "stopped" {
                        println!("{}", crate::ui::stopped_line(palette));
                    } else {
                        println!("{}", crate::ui::error_line(&message, palette));
                    }
                }
                CliEvent::Stream(StreamEvent::Notice(message)) => {
                    flush_markdown(&mut markdown);
                    println!("{}", crate::ui::note_line(&message, palette));
                }
                CliEvent::Finish(finish_summary) => {
                    summary = finish_summary;
                }
                CliEvent::Failed(message) => {
                    flush_markdown(&mut markdown);
                    println!("{}", crate::ui::error_line(&message, palette));
                }
                CliEvent::Plan { goal, steps, .. } => {
                    flush_markdown(&mut markdown);
                    println!("{}", crate::ui::bold(format!("plan · {goal}")));
                    print_lines(&crate::ui::plan_card(&steps, width, palette));
                }
                CliEvent::ToolApproval { sentence, .. } => {
                    flush_markdown(&mut markdown);
                    print_lines(&crate::ui::approval_card(
                        "tool approval",
                        &sentence,
                        width,
                        palette,
                    ));
                    println!(
                        "{}",
                        crate::ui::note_line(
                            "answer it in Aleph desktop · the daemon API has no CLI endpoint",
                            palette
                        )
                    );
                }
                CliEvent::ToolApprovalResolved { approved } => {
                    flush_markdown(&mut markdown);
                    println!(
                        "{}",
                        crate::ui::note_line(
                            &format!(
                                "tool approval {}",
                                if approved { "granted" } else { "denied" }
                            ),
                            palette
                        )
                    );
                }
                CliEvent::Ignore => {}
            }
            true
        })
        .await;

    flush_markdown(&mut markdown);
    if !any_text && !summary.trim().is_empty() {
        print_lines(&markdown.push_chunk(summary.trim()));
        flush_markdown(&mut markdown);
    }
    match result {
        Ok(run) => {
            if run.status == "failed" || is_cancelled_status(&run.status) {
                if let Some(error) = &run.error {
                    crate::ui::error(error);
                }
            } else if run.status != "queued" {
                crate::ui::footer(
                    turns.max(1),
                    tool_calls.max(tool_events),
                    tokens,
                    started.elapsed().as_millis(),
                );
            }
            run.exit_code()
        }
        Err(error) => {
            crate::ui::error(&error);
            EXIT_FAILURE
        }
    }
}

/// A short, safe hint about what a tool is touching. Arguments are read for the
/// path/command/op only; never printed wholesale.
pub fn tool_hint(input: &Value) -> String {
    let pick = |key: &str| {
        input
            .get(key)
            .and_then(|value| value.as_str())
            .map(str::to_string)
    };
    let raw = pick("path")
        .or_else(|| pick("file"))
        .or_else(|| pick("file_path"))
        .or_else(|| pick("command"))
        .or_else(|| pick("pattern"))
        .or_else(|| pick("query"))
        .or_else(|| pick("op"))
        .or_else(|| pick("symbol"))
        .or_else(|| pick("url"))
        .unwrap_or_default();
    let first = raw.lines().next().unwrap_or("").trim();
    truncate_chars(first, 72)
}

pub fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_hint_prefers_the_narrowest_argument() {
        assert_eq!(
            tool_hint(&json!({ "path": "src/main.rs", "command": "cargo test" })),
            "src/main.rs"
        );
        assert_eq!(
            tool_hint(&json!({ "command": "npm run build" })),
            "npm run build"
        );
        assert_eq!(tool_hint(&json!({ "op": "graph_notes" })), "graph_notes");
        assert_eq!(tool_hint(&json!({})), "");
    }

    #[test]
    fn tool_hint_truncates_on_char_boundaries() {
        let long = "a".repeat(200);
        let hint = tool_hint(&json!({ "path": long }));
        assert!(hint.chars().count() <= 72);
        assert!(hint.ends_with('…'));
    }

    #[test]
    fn empty_values_are_not_auth() {
        assert!(non_empty("   ").is_none());
        assert_eq!(non_empty("  x ").as_deref(), Some("x"));
    }

    #[test]
    fn remote_errors_use_the_json_message() {
        let message = error_from_body(r#"{"error":"directory is not allowed"}"#, 403);
        assert!(message.contains("403"), "{message}");
        assert!(message.contains("directory is not allowed"), "{message}");
        assert!(error_from_body("nope", 500).contains("500"));
    }

    #[test]
    fn http_statuses_classify_with_actionable_messages() {
        let cases = [
            (401, ApiErrorKind::AuthExpired, "token"),
            (403, ApiErrorKind::Forbidden, "403"),
            (404, ApiErrorKind::NotFound, "haru threads"),
            (409, ApiErrorKind::Conflict, "409"),
            (429, ApiErrorKind::RateLimited, "retry after 7s"),
            (500, ApiErrorKind::ServerError, "500"),
            (400, ApiErrorKind::BadRequest, "400"),
        ];
        for (status, kind, needle) in cases {
            let error = classify_http(status, Some(7), r#"{"error":"detail-here"}"#, &[]);
            assert_eq!(error.kind, kind, "status {status}");
            assert_eq!(error.status, Some(status));
            assert!(
                error.message.contains(needle),
                "{} -> {}",
                status,
                error.message
            );
            assert!(error.message.contains("detail-here"), "{}", error.message);
        }
        assert!(classify_http(429, None, "", &[]).message.contains("429"));
        assert!(classify_http(503, None, "", &[]).transient());
        assert!(!classify_http(404, None, "", &[]).transient());
    }

    #[test]
    fn retry_after_parses_delta_seconds_only() {
        assert_eq!(parse_retry_after("30"), Some(30));
        assert_eq!(parse_retry_after(" Wed, 21 Oct 2015 07:28:00 GMT"), None);
        assert_eq!(parse_retry_after(""), None);
    }

    #[test]
    fn secrets_never_survive_redaction() {
        let secret = "haru_remote_super-secret-token";
        let text = format!("failed with Bearer {secret} and raw {secret} present");
        let scrubbed = redact(&text, &[secret]);
        assert!(!scrubbed.contains(secret), "{scrubbed}");
        assert!(scrubbed.contains("Bearer ***"), "{scrubbed}");
        // Short strings are not treated as secrets (avoid mangling prose).
        assert_eq!(redact("a b c", &["b"]), "a b c");
        // And classified errors scrub the body too.
        let error = classify_http(
            401,
            None,
            &format!(r#"{{"error":"bad {secret}"}}"#),
            &[secret],
        );
        assert!(!error.message.contains(secret), "{}", error.message);
    }

    #[test]
    fn exit_codes_follow_the_run_status() {
        assert_eq!(exit_code_for_status("completed"), EXIT_OK);
        assert_eq!(exit_code_for_status("cancelled"), EXIT_CANCELLED);
        assert_eq!(exit_code_for_status("aborted"), EXIT_CANCELLED);
        assert_eq!(exit_code_for_status("failed"), EXIT_FAILURE);
        assert_eq!(exit_code_for_status("queued"), EXIT_FAILURE);
        assert_eq!(exit_code_for_status("running"), EXIT_FAILURE);
    }

    #[test]
    fn backoff_grows_then_caps() {
        let policy = ReconnectPolicy {
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(500),
            max_attempts_without_progress: 3,
            max_elapsed: Duration::from_secs(5),
        };
        assert_eq!(policy.delay_for_attempt(0), Duration::from_millis(100));
        assert_eq!(policy.delay_for_attempt(1), Duration::from_millis(200));
        assert_eq!(policy.delay_for_attempt(2), Duration::from_millis(400));
        assert_eq!(policy.delay_for_attempt(9), Duration::from_millis(500));
        assert!(!policy.exhausted(Instant::now(), 2));
        assert!(policy.exhausted(Instant::now(), 3));
    }

    #[test]
    fn dedupe_drops_replayed_sequences() {
        let mut dedup = EventDedup::default();
        assert!(dedup.accept(Some("1")));
        assert!(dedup.accept(Some("2")));
        assert!(
            !dedup.accept(Some("2")),
            "replay of the last seq is dropped"
        );
        assert!(!dedup.accept(Some("1")));
        assert!(dedup.accept(Some("10")));
        assert_eq!(dedup.last_event_id(), Some("10"));
        // Non-numeric ids use the seen-set.
        assert!(dedup.accept(Some("evt-a")));
        assert!(!dedup.accept(Some("evt-a")));
        assert_eq!(dedup.last_event_id(), Some("evt-a"));
        // No id: cannot dedupe, always deliver.
        assert!(dedup.accept(None));
        assert_eq!(
            dedup.last_event_id(),
            Some("evt-a"),
            "id-less events do not lose the resume point"
        );
    }

    #[test]
    fn plan_and_approval_events_keep_their_typed_shape() {
        let plan = map_session_event(
            "session.plan.awaiting",
            &json!({ "goal": "do it", "plan_id": "p1", "tasks": [{ "title": "one" }, { "title": "two" }] }),
        );
        match plan {
            CliEvent::Plan {
                plan_id,
                goal,
                steps,
            } => {
                assert_eq!(plan_id, "p1");
                assert_eq!(goal, "do it");
                assert_eq!(steps, vec!["one".to_string(), "two".to_string()]);
            }
            _ => panic!("expected Plan"),
        }
        // The flat renderer still receives one readable Notice line.
        let notice = map_session_event(
            "session.plan.awaiting",
            &json!({ "goal": "do it", "plan_id": "p1", "tasks": [{}] }),
        )
        .into_stream_event()
        .expect("plan notice");
        match notice {
            StreamEvent::Notice(text) => {
                assert!(text.contains("plan awaiting approval: do it"), "{text}");
                assert!(text.contains("1 task"), "{text}");
            }
            _ => panic!("expected notice"),
        }
        let approval = map_session_event(
            "session.tool.approval_pending",
            &json!({ "approval_id": "a1", "sentence": "Haru wants to run X", "tool": "run_command" }),
        );
        match approval {
            CliEvent::ToolApproval {
                approval_id,
                sentence,
            } => {
                assert_eq!(approval_id, "a1");
                assert!(sentence.contains("run X"));
            }
            _ => panic!("expected ToolApproval"),
        }
        assert!(matches!(
            map_session_event("session.steer.delivered", &json!({})),
            CliEvent::Stream(StreamEvent::Notice(_))
        ));
        assert!(matches!(
            map_session_event("session.text.ended", &json!({ "text": "full" })),
            CliEvent::Ignore
        ));
    }

    #[test]
    fn execution_ledger_maps_to_status_counts_without_titles() {
        let event = map_session_event(
            "session.execution_ledger",
            &json!({
                "session_id": "s1",
                "timestamp": 1,
                "execution_ledger": {
                    "requirement_revision": 2,
                    "strategy_revision": 1,
                    "environment_revision": 0,
                    "evidence_revision": 3,
                    "tasks": [
                        { "id": "t1", "title": "secret plan", "status": "open",
                          "evidence_count": 1, "failure_count": 0 },
                        { "id": "t2", "title": "done thing", "status": "accepted",
                          "evidence_count": 2, "failure_count": 0 },
                        { "id": "t3", "title": "second open", "status": "open",
                          "evidence_count": 0, "failure_count": 1 },
                        { "id": "t4", "title": "second accepted", "status": "accepted",
                          "evidence_count": 0, "failure_count": 2 }
                    ]
                }
            }),
        );
        match event {
            CliEvent::Stream(StreamEvent::Ledger(progress)) => {
                assert_eq!((progress.open, progress.accepted), (2, 2));
                assert_eq!(progress.evidence, 3);
                assert_eq!(progress.failures, 3);
                let line = progress.line();
                assert_eq!(
                    line,
                    "ledger · 2 open · 2 accepted · 3 evidence · 3 failures"
                );
                assert!(!line.contains("secret plan"), "{line}");
            }
            _ => panic!("expected Ledger"),
        }
    }

    #[test]
    fn execution_ledger_absent_or_unknown_is_not_guessed() {
        // No projection: nothing to render rather than an invented empty ledger.
        assert!(matches!(
            map_session_event(
                "session.execution_ledger",
                &json!({ "session_id": "s1", "timestamp": 1 })
            ),
            CliEvent::Ignore
        ));
        let event = map_session_event(
            "session.execution_ledger",
            &json!({ "execution_ledger": { "tasks": [
                { "status": "open", "evidence_count": 1 },
                { "status": "accepted", "evidence_count": 2 },
                { "status": "succeeded", "evidence_count": 4, "failure_count": 1 },
                { "status": "brand_new_state", "evidence_count": 0, "failure_count": 1 }
            ]}}),
        );
        match event {
            CliEvent::Stream(StreamEvent::Ledger(progress)) => {
                assert_eq!(progress.open, 1);
                assert_eq!(progress.accepted, 1);
                // Retired and unknown states are not classified.
                assert_eq!(progress.evidence, 7);
                assert_eq!(progress.failures, 2);
            }
            _ => panic!("expected Ledger"),
        }
    }

    #[test]
    fn ledger_json_carries_counts_only() {
        let value = stream_event_json(&StreamEvent::Ledger(LedgerProgress {
            open: 1,
            accepted: 2,
            evidence: 4,
            failures: 1,
        }));
        assert_eq!(value["event"], "ledger");
        assert_eq!(value["open"], 1);
        assert_eq!(value["accepted"], 2);
        assert_eq!(value["failures"], 1);
        assert!(value.get("tasks").is_none());
        assert!(value.get("succeeded").is_none());
    }

    #[test]
    fn query_components_are_percent_encoded() {
        assert_eq!(url_encode_component("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(url_encode_component("plain-1_2.txt"), "plain-1_2.txt");
    }

    // -- mock daemon ---------------------------------------------------------
    //
    // A hand-rolled HTTP/1.1 server on a loopback socket: records every
    // request (method, path, headers, body) and answers from a script. No
    // desktop app, no extra dev-dependencies.

    #[derive(Debug, Clone)]
    struct Recorded {
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl Recorded {
        fn header(&self, name: &str) -> Option<String> {
            self.headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        }
    }

    struct MockDaemon {
        base_url: String,
        requests: Arc<std::sync::Mutex<Vec<Recorded>>>,
    }

    impl MockDaemon {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(&Recorded, usize) -> (u16, Vec<(String, String)>, String) + Send + Sync + 'static,
        {
            use std::io::{BufRead, BufReader, Read as _, Write as _};
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
            let port = listener.local_addr().expect("mock addr").port();
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let recorded = requests.clone();
            let handler = Arc::new(handler);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let recorded = recorded.clone();
                    let handler = handler.clone();
                    std::thread::spawn(move || {
                        let mut reader = BufReader::new(match stream.try_clone() {
                            Ok(cloned) => cloned,
                            Err(_) => return,
                        });
                        let mut first = String::new();
                        if reader.read_line(&mut first).is_err() {
                            return;
                        }
                        let mut parts = first.split_whitespace();
                        let method = parts.next().unwrap_or("").to_string();
                        let path = parts.next().unwrap_or("").to_string();
                        let mut headers = Vec::new();
                        let mut content_length = 0usize;
                        loop {
                            let mut line = String::new();
                            match reader.read_line(&mut line) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {
                                    let trimmed = line.trim_end_matches(['\r', '\n']);
                                    if trimmed.is_empty() {
                                        break;
                                    }
                                    if let Some((key, value)) = trimmed.split_once(':') {
                                        let value = value.trim().to_string();
                                        if key.eq_ignore_ascii_case("content-length") {
                                            content_length = value.parse().unwrap_or(0);
                                        }
                                        headers.push((key.trim().to_string(), value));
                                    }
                                }
                            }
                        }
                        let mut body_bytes = vec![0u8; content_length];
                        if content_length > 0 {
                            let _ = reader.read_exact(&mut body_bytes);
                        }
                        let request = Recorded {
                            method,
                            path,
                            headers,
                            body: String::from_utf8_lossy(&body_bytes).to_string(),
                        };
                        let call_index = {
                            let mut guard = recorded.lock().expect("lock");
                            guard.push(request.clone());
                            guard.len() - 1
                        };
                        let (status, extra_headers, body) = handler(&request, call_index);
                        let status_text = match status {
                            200 => "OK",
                            201 => "Created",
                            401 => "Unauthorized",
                            403 => "Forbidden",
                            404 => "Not Found",
                            409 => "Conflict",
                            429 => "Too Many Requests",
                            500 => "Internal Server Error",
                            _ => "Status",
                        };
                        let mut head = format!(
                            "HTTP/1.1 {status} {status_text}\r\ncontent-length: {}\r\nconnection: close\r\n",
                            body.len()
                        );
                        for (key, value) in &extra_headers {
                            head.push_str(&format!("{key}: {value}\r\n"));
                        }
                        head.push_str("\r\n");
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(body.as_bytes());
                        let _ = stream.flush();
                    });
                }
            });
            Self {
                base_url: format!("http://127.0.0.1:{port}"),
                requests,
            }
        }

        fn recorded(&self) -> Vec<Recorded> {
            self.requests.lock().expect("lock").clone()
        }

        fn find(&self, needle: &str) -> Vec<Recorded> {
            self.recorded()
                .into_iter()
                .filter(|r| r.path.contains(needle))
                .collect()
        }
    }

    fn fast_desktop(base_url: String, token: &str) -> Desktop {
        let mut desktop = Desktop::new(base_url, token.to_string()).expect("desktop");
        desktop.reconnect = ReconnectPolicy {
            initial_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            max_attempts_without_progress: 6,
            max_elapsed: Duration::from_secs(10),
        };
        // Never let a developer machine's real ~/.haru/daemon.json redirect a
        // mock-daemon test; tests that exercise re-binding set their own.
        desktop.rebase_source = Arc::new(|| None);
        desktop
    }

    fn run_request() -> RunRequest {
        RunRequest {
            dir: "C:/work".to_string(),
            prompt: "hello".to_string(),
            thread_id: Some("cli-test".to_string()),
            provider: None,
            model: None,
            endpoint: None,
            api_key: None,
            mode: Some("build".to_string()),
            kind: None,
            apply: false,
        }
    }

    fn sse(status: u16, frames: &[&str]) -> (u16, Vec<(String, String)>, String) {
        (
            status,
            vec![("content-type".to_string(), "text/event-stream".to_string())],
            frames.concat(),
        )
    }

    #[tokio::test]
    async fn stream_resumes_with_last_event_id_and_dedupes_replay() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = connections.clone();
        let mock = MockDaemon::start(move |request, _| {
            if request.path.contains("/api/v1/runs") && request.method == "POST" {
                return (200, vec![], r#"{"session_id":"s1"}"#.to_string());
            }
            if request.path.contains("/events") {
                let n = counter.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // First attach: two events, then the socket closes
                    // mid-run (connection: close ends the response body).
                    return sse(
                        200,
                        &[
                            "id: 1\nevent: session.text.delta\ndata: {\"text\":\"hel\"}\n\n",
                            "id: 2\nevent: session.text.delta\ndata: {\"text\":\"lo\"}\n\n",
                        ],
                    );
                }
                // Reconnect: daemon replays from Last-Event-ID (inclusive
                // replay of seq 2 here) then finishes.
                return sse(
                    200,
                    &[
                        "id: 2\nevent: session.text.delta\ndata: {\"text\":\"lo\"}\n\n",
                        "id: 3\nevent: session.finish\ndata: {\"summary\":\"done\"}\n\n",
                    ],
                );
            }
            if request.path.contains("/api/v1/runs/s1") {
                return (200, vec![], r#"{"status":"running"}"#.to_string());
            }
            (404, vec![], r#"{"error":"unhandled"}"#.to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok-1");
        let seen: Arc<std::sync::Mutex<Vec<StreamEvent>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let result = desktop
            .run(&run_request(), &mut |event| {
                sink.lock().expect("lock").push(event);
                true
            })
            .await
            .expect("run completes after resume");
        assert_eq!(result.status, "completed");
        assert_eq!(result.session_id.as_deref(), Some("s1"));
        let texts: Vec<String> = seen
            .lock()
            .expect("lock")
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            vec!["hel".to_string(), "lo".to_string()],
            "replayed seq 2 must be deduped"
        );
        let event_requests = mock.find("/events");
        assert_eq!(event_requests.len(), 2, "exactly one reconnect");
        assert_eq!(
            event_requests[1].header("last-event-id").as_deref(),
            Some("2"),
            "reconnect must carry Last-Event-ID"
        );
    }

    #[tokio::test]
    async fn plan_awaiting_is_answered_exactly_once() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/approve-plan") {
                return (200, vec![], r#"{"approved":true}"#.to_string());
            }
            if request.path.contains("/api/v1/runs") && request.method == "POST" {
                return (200, vec![], r#"{"session_id":"s1"}"#.to_string());
            }
            if request.path.contains("/events") {
                return sse(
                    200,
                    &[
                        "id: 1\nevent: session.plan.awaiting\ndata: {\"goal\":\"g\",\"plan_id\":\"p1\",\"tasks\":[{}],\"session_id\":\"s1\"}\n\n",
                        // Same plan announced again on the legacy channel.
                        "id: 2\nevent: session.plan.awaiting\ndata: {\"goal\":\"g\",\"plan_id\":\"p1\",\"tasks\":[{}],\"session_id\":\"s1\"}\n\n",
                        "id: 3\nevent: session.finish\ndata: {\"summary\":\"ok\"}\n\n",
                    ],
                );
            }
            if request.path.contains("/api/v1/runs/s1") {
                return (200, vec![], r#"{"status":"completed"}"#.to_string());
            }
            (404, vec![], "{}".to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok-1");
        let mut sink = |_: StreamEvent| true;
        let result = desktop.run(&run_request(), &mut sink).await.expect("run");
        assert_eq!(result.status, "completed");
        assert_eq!(
            mock.find("/approve-plan").len(),
            1,
            "plan gate must be answered once per plan_id"
        );
    }

    #[tokio::test]
    async fn gate_commands_use_one_authenticated_route_each() {
        let mock = MockDaemon::start(|request, _| {
            let path = request.path.as_str();
            if path.ends_with("/pending") {
                return (
                    200,
                    vec![],
                    r#"{"session_id":"s1","status":"running","aborted":false,"terminal":false,"approvals":[{"approval_id":"a1","session_id":"s1","tool":"run_command","resource":"cargo test","sentence":"Haru wants to run: cargo test"}],"plan":{"plan_id":"p1","goal":"ship","tasks":[]}}"#
                        .to_string(),
                );
            }
            if path.contains("/approvals/a1") {
                assert!(
                    request.body.contains("\"approved\":true"),
                    "{}",
                    request.body
                );
                return (
                    200,
                    vec![],
                    r#"{"resolved":true,"session_id":"s1","approval_id":"a1","approved":true}"#
                        .to_string(),
                );
            }
            if path.contains("/reject-plan") {
                return (
                    200,
                    vec![],
                    r#"{"rejected":true,"session_id":"s1"}"#.to_string(),
                );
            }
            if path.ends_with("/question") {
                return (
                    200,
                    vec![],
                    r#"{"question_id":"q:s1:2","session_id":"s1","thread_id":"t1","header":"Release","questions":[{"question":"Which DB?","options":["SQLite","Postgres"],"multiSelect":false,"allow_other":true}],"allow_other":true,"answerable":true}"#
                        .to_string(),
                );
            }
            if path.ends_with("/answer") {
                assert!(request.body.contains("Postgres"), "{}", request.body);
                assert!(request.body.contains("q:s1:2"), "{}", request.body);
                return (
                    200,
                    vec![],
                    r#"{"answered":true,"question_id":"q:s1:2","session_id":"s1","thread_id":"t1","follow_up_session_id":"s2"}"#
                        .to_string(),
                );
            }
            if path.starts_with("/api/v1/skills") {
                assert!(path.contains("dir=C%3A%2Fwork"), "{path}");
                return (
                    200,
                    vec![],
                    r#"{"skills":[{"name":"rust-core","source":"project","trust":"project","description":"Rust guidance"}]}"#
                        .to_string(),
                );
            }
            (404, vec![], r#"{"error":"unhandled"}"#.to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok-1");

        let gates = desktop.pending_gates("s1").await.expect("pending");
        assert_eq!(gates.approval_ids(), vec!["a1"]);
        assert_eq!(gates.plan_id().as_deref(), Some("p1"));
        let resolved = desktop
            .resolve_approval("s1", "a1", true)
            .await
            .expect("approval");
        assert_eq!(resolved["resolved"], true);
        let rejected = desktop.reject_plan("s1").await.expect("reject plan");
        assert_eq!(rejected["rejected"], true);

        let question = desktop
            .pending_question("s1")
            .await
            .expect("question")
            .expect("one pending");
        assert_eq!(question.questions[0].options, vec!["SQLite", "Postgres"]);
        let answered = desktop
            .answer_question(
                "s1",
                &AnswerRequest {
                    answer: "Answers:\n1. Which DB?\n   Postgres".into(),
                    question_id: Some(question.question_id.clone()),
                    ..Default::default()
                },
            )
            .await
            .expect("answer");
        assert_eq!(answered["follow_up_session_id"], "s2");

        let skills = desktop.skills("C:/work").await.expect("skills");
        assert_eq!(skills["skills"][0]["name"], "rust-core");

        // Every route goes through the bearer token, like the run routes.
        for request in mock.recorded() {
            assert_eq!(
                request.header("authorization").as_deref(),
                Some("Bearer tok-1"),
                "{}",
                request.path
            );
        }
    }

    #[tokio::test]
    async fn duplicate_and_stale_gate_answers_are_conflicts() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/answer") {
                return (
                    409,
                    vec![],
                    r#"{"error":"This question is already being answered."}"#.to_string(),
                );
            }
            if request.path.contains("/approvals/") {
                return (
                    409,
                    vec![],
                    r#"{"error":"Unknown or already-decided approval: a1"}"#.to_string(),
                );
            }
            if request.path.contains("/reject-plan") {
                return (
                    409,
                    vec![],
                    r#"{"error":"This run has already ended; the plan can no longer be rejected."}"#
                        .to_string(),
                );
            }
            (404, vec![], r#"{"error":"unhandled"}"#.to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok-1");

        let approval = desktop
            .resolve_approval("s1", "a1", true)
            .await
            .expect_err("duplicate approval");
        assert_eq!(approval.kind, ApiErrorKind::Conflict);
        let plan = desktop.reject_plan("s1").await.expect_err("stale plan");
        assert_eq!(plan.kind, ApiErrorKind::Conflict);
        let answer = desktop
            .answer_question(
                "s1",
                &AnswerRequest {
                    answer: "x".into(),
                    question_id: Some("q:s1:2".into()),
                    ..Default::default()
                },
            )
            .await
            .expect_err("duplicate answer");
        assert_eq!(answer.kind, ApiErrorKind::Conflict);
    }

    #[tokio::test]
    async fn steer_queue_and_cancel_use_the_daemon_endpoints() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/steer") {
                return (
                    200,
                    vec![],
                    r#"{"steered":true,"status":"queued","session_id":"s1","steer_id":"st1","reason":null}"#
                        .to_string(),
                );
            }
            if request.path.contains("/queue/q1/cancel") {
                return (200, vec![], r#"{"cancelled":true}"#.to_string());
            }
            if request.path == "/api/v1/queue" || request.path.starts_with("/api/v1/queue?") {
                return (
                    200,
                    vec![],
                    r#"{"queue":[{"id":"q1","prompt":"later"}]}"#.to_string(),
                );
            }
            if request.path.contains("/abort") {
                return (200, vec![], r#"{"aborted":true}"#.to_string());
            }
            if request.path.contains("/memory/shared") {
                return (
                    200,
                    vec![],
                    r#"[{"title":"note","body":"remember this","tags":[]}]"#.to_string(),
                );
            }
            if request.path.contains("/threads/t1") {
                return (
                    200,
                    vec![],
                    r#"{"thread_id":"t1","project_dir":"C:/work","status":"running","latest_prompt":"hi","runs":[],"files_changed":[]}"#
                        .to_string(),
                );
            }
            if request.path.contains("/api/v1/threads") {
                return (
                    200,
                    vec![],
                    r#"{"threads":[{"thread_id":"t1","status":"running","latest_prompt":"hi"}]}"#
                        .to_string(),
                );
            }
            (404, vec![], r#"{"error":"unhandled"}"#.to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok-1");
        let receipt = desktop.steer("s1", "focus on tests").await.expect("steer");
        assert!(receipt.delivered());
        assert_eq!(receipt.steer_id.as_deref(), Some("st1"));
        let steer_request = &mock.find("/steer")[0];
        assert!(
            steer_request.body.contains("focus on tests"),
            "{}",
            steer_request.body
        );

        let queue = desktop.queue(Some("C:/work")).await.expect("queue");
        assert_eq!(queue["queue"][0]["id"], "q1");
        let cancelled = desktop.cancel_queue("q1").await.expect("cancel queue");
        assert_eq!(cancelled["cancelled"], true);

        let aborted = desktop.abort("s1").await.expect("abort");
        assert_eq!(aborted["aborted"], true);

        let memory = desktop.memory_shared("note", 5).await.expect("memory");
        assert_eq!(memory[0]["title"], "note");
        let memory_request = mock.find("/memory/shared")[0].clone();
        assert!(
            memory_request.path.contains("limit=5"),
            "{}",
            memory_request.path
        );

        let threads = desktop.threads().await.expect("threads");
        assert_eq!(threads["threads"][0]["thread_id"], "t1");
        let thread = desktop.thread("t1").await.expect("thread");
        assert_eq!(thread["status"], "running");
    }

    #[tokio::test]
    async fn auth_expiry_rotates_the_token_and_retries_once() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let rotated = Arc::new(AtomicBool::new(false));
        let flag = rotated.clone();
        let mock = MockDaemon::start(move |request, _| {
            let authed = request
                .header("authorization")
                .map(|v| v == "Bearer tok-2")
                .unwrap_or(false);
            if !authed && !flag.swap(true, Ordering::SeqCst) {
                return (401, vec![], r#"{"error":"expired"}"#.to_string());
            }
            if authed {
                return (200, vec![], r#"{"threads":[]}"#.to_string());
            }
            (401, vec![], r#"{"error":"expired"}"#.to_string())
        });
        let mut desktop = fast_desktop(mock.base_url.clone(), "tok-1");
        desktop.token_source = Arc::new(|_| Some("tok-2".to_string()));
        let threads = desktop.threads().await.expect("rotated token is accepted");
        assert_eq!(threads["threads"], json!([]));
        assert_eq!(desktop.token(), "tok-2");
        assert_eq!(mock.find("/api/v1/threads").len(), 2);
    }

    #[tokio::test]
    async fn auth_rejection_without_rotation_is_classified() {
        let mock = MockDaemon::start(|_, _| {
            (
                401,
                vec![],
                r#"{"error":"Pair this device first"}"#.to_string(),
            )
        });
        let mut desktop = fast_desktop(mock.base_url.clone(), "tok-dead");
        desktop.token_source = Arc::new(|_| None);
        let error = desktop.threads().await.expect_err("401 surfaces");
        assert_eq!(error.kind, ApiErrorKind::AuthExpired);
        assert!(error.message.contains("401"), "{}", error.message);
        assert!(
            !error.message.contains("tok-dead"),
            "token must not leak: {}",
            error.message
        );
        // Exactly one attempt: no refresh source, no retry loop.
        assert_eq!(mock.find("/api/v1/threads").len(), 1);
    }

    #[tokio::test]
    async fn start_failure_is_classified_not_dumped() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/api/v1/runs") {
                return (500, vec![], "boom".to_string());
            }
            (404, vec![], "{}".to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok-1");
        let mut sink = |_: StreamEvent| true;
        let error = desktop
            .run(&run_request(), &mut sink)
            .await
            .expect_err("500 surfaces");
        assert!(error.contains("500"), "{error}");
        assert!(error.contains("doctor"), "{error}");
    }

    #[test]
    fn retry_events_are_one_parseable_json_line() {
        let value = stream_event_json(&StreamEvent::Retry {
            attempt: 2,
            delay_ms: 1500,
        });
        assert_eq!(value["event"], "retry");
        assert_eq!(value["attempt"], 2);
        assert_eq!(value["delay_ms"], 1500);
    }

    #[tokio::test]
    async fn json_one_shot_emits_parseable_lines_and_exit_zero() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/api/v1/runs") && request.method == "POST" {
                return (200, vec![], r#"{"session_id":"s9"}"#.to_string());
            }
            if request.path.contains("/events") {
                return sse(
                    200,
                    &[
                        "id: 1\nevent: session.text.delta\ndata: {\"text\":\"hi\"}\n\n",
                        "id: 2\nevent: session.finish\ndata: {\"summary\":\"ok\"}\n\n",
                    ],
                );
            }
            (200, vec![], r#"{"status":"completed"}"#.to_string())
        });
        let backend = Backend::Desktop(fast_desktop(mock.base_url.clone(), "tok-1"));
        let mut out: Vec<u8> = Vec::new();
        let code = run_once_json(&backend, &run_request(), &mut out).await;
        assert_eq!(code, EXIT_OK);
        let text = String::from_utf8(out).expect("utf8");
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line is JSON"))
            .collect();
        assert!(lines
            .iter()
            .any(|v| v["event"] == "text" && v["text"] == "hi"));
        let last = lines.last().expect("result line");
        assert_eq!(last["event"], "result");
        assert_eq!(last["status"], "completed");
        assert_eq!(last["session_id"], "s9");
    }

    #[tokio::test]
    async fn remote_stream_dedupes_history_replay_positionally() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = connections.clone();
        let polls = Arc::new(AtomicUsize::new(0));
        let poll_counter = polls.clone();
        let mock = MockDaemon::start(move |request, _| {
            if request.path.contains("/v1/tasks") && request.method == "POST" {
                return (200, vec![], r#"{"id":"task1"}"#.to_string());
            }
            if request.path.contains("/events") {
                let n = counter.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    return sse(
                        200,
                        &[
                            "event: tool\ndata: {\"kind\":\"tool\",\"message\":\"read_file ok\"}\n\n",
                        ],
                    );
                }
                // Full-history replay, then the terminal done event.
                return sse(
                    200,
                    &[
                        "event: tool\ndata: {\"kind\":\"tool\",\"message\":\"read_file ok\"}\n\n",
                        "event: done\ndata: {\"kind\":\"done\",\"message\":\"completed\"}\n\n",
                    ],
                );
            }
            if request.path.contains("/v1/tasks/task1") {
                // First poll (after the dropped stream) still running; by
                // the final view the task has completed.
                let n = poll_counter.fetch_add(1, Ordering::SeqCst);
                let status = if n == 0 { "running" } else { "completed" };
                return (200, vec![], format!(r#"{{"status":"{status}"}}"#));
            }
            (404, vec![], "{}".to_string())
        });
        let mut remote = Remote::new(mock.base_url.clone(), "tok".to_string()).expect("remote");
        remote.reconnect = ReconnectPolicy {
            initial_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            max_attempts_without_progress: 6,
            max_elapsed: Duration::from_secs(10),
        };
        let backend = Backend::Remote(remote);
        // The mock's first GET task view says "running" for both polls, but
        // the replayed done event terminates the stream first.
        let mut tools = 0usize;
        let result = backend
            .run(&run_request(), &mut |event| {
                if matches!(event, StreamEvent::ToolEnd { .. }) {
                    tools += 1;
                }
                true
            })
            .await
            .expect("remote run");
        assert_eq!(tools, 1, "replayed tool event must be delivered once");
        assert_eq!(result.status, "completed");
        assert_eq!(result.session_id.as_deref(), Some("task1"));
    }

    #[tokio::test]
    async fn auth_failure_rebinds_to_a_restarted_daemon() {
        // The old daemon still answers but rejects the stale token; the daemon
        // file now names a different port and token (a desktop restart).
        let old = MockDaemon::start(|_, _| (401, vec![], r#"{"error":"stale token"}"#.to_string()));
        let new = MockDaemon::start(|request, _| {
            if request.path.contains("/api/v1/threads") {
                return (200, vec![], r#"{"threads":[]}"#.to_string());
            }
            (404, vec![], "{}".to_string())
        });
        let mut desktop = fast_desktop(old.base_url.clone(), "stale-token");
        desktop.rebase_source = {
            let url = new.base_url.clone();
            Arc::new(move || Some((url.clone(), "fresh-token".to_string())))
        };
        let threads = desktop.threads().await.expect("re-bind retries once");
        assert_eq!(threads["threads"], json!([]));
        assert_eq!(desktop.base_url(), new.base_url);
        assert_eq!(desktop.token(), "fresh-token");
        assert_eq!(
            old.find("/api/v1/threads").len(),
            1,
            "only the first attempt hit the old daemon"
        );
        assert_eq!(new.find("/api/v1/threads").len(), 1);
    }

    #[tokio::test]
    async fn start_errors_redact_the_provider_api_key() {
        let key = "sk-live-super-secret-provider-key";
        let leaked = key.to_string();
        let mock = MockDaemon::start(move |request, _| {
            if request.path.contains("/api/v1/runs") {
                return (
                    500,
                    vec![],
                    format!(r#"{{"error":"provider rejected {leaked}"}}"#),
                );
            }
            (404, vec![], "{}".to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok-1");
        let mut request = run_request();
        request.api_key = Some(key.to_string());
        let mut sink = |_: StreamEvent| true;
        let error = desktop
            .run(&request, &mut sink)
            .await
            .expect_err("500 surfaces");
        assert!(!error.contains(key), "api key leaked: {error}");
        assert!(error.contains("500"), "{error}");
    }

    #[tokio::test]
    async fn remote_reconnect_resumes_from_last_event_id() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = connections.clone();
        let polls = Arc::new(AtomicUsize::new(0));
        let poll_counter = polls.clone();
        let mock = MockDaemon::start(move |request, _| {
            if request.path.contains("/v1/tasks") && request.method == "POST" {
                return (200, vec![], r#"{"id":"task1"}"#.to_string());
            }
            if request.path.contains("/events") {
                let n = counter.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    return sse(
                        200,
                        &["id: 1\nevent: tool\ndata: {\"kind\":\"tool\",\"message\":\"read_file ok\"}\n\n"],
                    );
                }
                return sse(
                    200,
                    &["id: 2\nevent: done\ndata: {\"kind\":\"done\",\"message\":\"completed\"}\n\n"],
                );
            }
            if request.path.contains("/v1/tasks/task1") {
                let n = poll_counter.fetch_add(1, Ordering::SeqCst);
                let status = if n == 0 { "running" } else { "completed" };
                return (200, vec![], format!(r#"{{"status":"{status}"}}"#));
            }
            (404, vec![], "{}".to_string())
        });
        let mut remote = Remote::new(mock.base_url.clone(), "tok".to_string()).expect("remote");
        remote.reconnect = ReconnectPolicy {
            initial_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            max_attempts_without_progress: 6,
            max_elapsed: Duration::from_secs(10),
        };
        let backend = Backend::Remote(remote);
        let mut tools = 0usize;
        let result = backend
            .run(&run_request(), &mut |event| {
                if matches!(event, StreamEvent::ToolEnd { .. }) {
                    tools += 1;
                }
                true
            })
            .await
            .expect("remote run");
        assert_eq!(tools, 1);
        assert_eq!(result.status, "completed");
        let event_requests = mock.find("/events");
        assert_eq!(event_requests.len(), 2, "exactly one reconnect");
        assert_eq!(
            event_requests[1].header("last-event-id").as_deref(),
            Some("1"),
            "remote reconnect must resume from the SSE id"
        );
    }

    #[tokio::test]
    async fn remote_task_inspection_reads_list_artifact_and_diff() {
        let mock = MockDaemon::start(|request, _| {
            if request.path == "/v1/tasks" {
                return (
                    200,
                    vec![],
                    r#"[{"id":"t1","kind":"pr","status":"completed","goal":"review"}]"#.to_string(),
                );
            }
            if request.path.contains("/v1/tasks/t1/artifact") {
                return (200, vec![], "# Report\nok".to_string());
            }
            if request.path.contains("/v1/tasks/t1/diff") {
                return (200, vec![], "--- a/x\n+++ b/x\n".to_string());
            }
            (404, vec![], "{}".to_string())
        });
        let backend =
            Backend::Remote(Remote::new(mock.base_url.clone(), "tok".to_string()).expect("remote"));
        let tasks = backend.tasks().await.expect("tasks");
        assert_eq!(tasks[0]["id"], "t1");
        let artifact = backend.task_artifact("t1").await.expect("artifact");
        assert!(artifact.contains("Report"), "{artifact}");
        let diff = backend.task_diff("t1").await.expect("diff");
        assert!(diff.contains("+++ b/x"), "{diff}");
    }

    #[tokio::test]
    async fn task_inspection_is_unsupported_on_the_desktop_backend() {
        let backend = Backend::Desktop(fast_desktop("http://127.0.0.1:1".to_string(), "tok"));
        assert_eq!(
            backend.tasks().await.expect_err("unsupported").kind,
            ApiErrorKind::Unsupported
        );
        assert_eq!(
            backend
                .task_artifact("t1")
                .await
                .expect_err("unsupported")
                .kind,
            ApiErrorKind::Unsupported
        );
        assert_eq!(
            backend.task_diff("t1").await.expect_err("unsupported").kind,
            ApiErrorKind::Unsupported
        );
    }

    #[tokio::test]
    async fn rich_run_surfaces_plan_events_typed() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/approve-plan") {
                return (200, vec![], r#"{"approved":true}"#.to_string());
            }
            if request.path.contains("/api/v1/runs") && request.method == "POST" {
                return (200, vec![], r#"{"session_id":"s1"}"#.to_string());
            }
            if request.path.contains("/events") {
                return sse(
                    200,
                    &[
                        "id: 1\nevent: session.plan.awaiting\ndata: {\"goal\":\"g\",\"plan_id\":\"p1\",\"tasks\":[{\"title\":\"t\"}]}\n\n",
                        "id: 2\nevent: session.finish\ndata: {\"summary\":\"ok\"}\n\n",
                    ],
                );
            }
            if request.path.contains("/api/v1/runs/s1") {
                return (200, vec![], r#"{"status":"completed"}"#.to_string());
            }
            (404, vec![], "{}".to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok");
        let mut saw_plan = false;
        let result = desktop
            .run_rich(&run_request(), &mut |event| {
                if let CliEvent::Plan { steps, .. } = event {
                    assert_eq!(steps, vec!["t".to_string()]);
                    saw_plan = true;
                }
                true
            })
            .await
            .expect("rich run");
        assert!(saw_plan, "plan event must stay typed for the card renderer");
        assert_eq!(result.status, "completed");
    }

    #[tokio::test]
    async fn one_shot_human_returns_the_run_exit_code() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/api/v1/runs") && request.method == "POST" {
                return (200, vec![], r#"{"session_id":"s1"}"#.to_string());
            }
            if request.path.contains("/events") {
                return sse(
                    200,
                    &["id: 1\nevent: session.error\ndata: {\"message\":\"boom\"}\n\n"],
                );
            }
            if request.path.contains("/api/v1/runs/s1") {
                return (
                    200,
                    vec![],
                    r#"{"status":"failed","error":"boom"}"#.to_string(),
                );
            }
            (404, vec![], "{}".to_string())
        });
        let backend = Backend::Desktop(fast_desktop(mock.base_url.clone(), "tok"));
        assert_eq!(run_once_human(&backend, &run_request()).await, EXIT_FAILURE);
    }

    #[tokio::test]
    async fn one_shot_human_uses_130_for_a_cancelled_run() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/api/v1/runs") && request.method == "POST" {
                return (200, vec![], r#"{"session_id":"s1"}"#.to_string());
            }
            if request.path.contains("/events") {
                return sse(
                    200,
                    &["id: 1\nevent: session.text.delta\ndata: {\"text\":\"partial\"}\n\n"],
                );
            }
            if request.path.contains("/api/v1/runs/s1") {
                return (200, vec![], r#"{"status":"cancelled"}"#.to_string());
            }
            (404, vec![], "{}".to_string())
        });
        let backend = Backend::Desktop(fast_desktop(mock.base_url.clone(), "tok"));
        assert_eq!(
            run_once_human(&backend, &run_request()).await,
            EXIT_CANCELLED
        );
    }

    #[tokio::test]
    async fn desktop_status_reads_the_daemon_status_endpoint() {
        let mock = MockDaemon::start(|request, _| {
            if request.path.contains("/api/v1/status") {
                return (
                    200,
                    vec![],
                    r#"{"ok":true,"version":"9.9.9","threads":2,"runs":3,"queue":1,"paired_clients":1,"server":null}"#
                        .to_string(),
                );
            }
            (404, vec![], "{}".to_string())
        });
        let desktop = fast_desktop(mock.base_url.clone(), "tok");
        let status = desktop.status().await.expect("status");
        assert_eq!(status["version"], "9.9.9");
        assert_eq!(status["queue"], 1);
    }

    #[tokio::test]
    async fn remote_status_reports_health_and_auth() {
        let mock = MockDaemon::start(|request, _| {
            if request.path == "/health" {
                return (200, vec![], r#"{"ok":true,"version":"9.9.9"}"#.to_string());
            }
            if request.path == "/v1/models" {
                return (200, vec![], r#"{"data":[]}"#.to_string());
            }
            (404, vec![], "{}".to_string())
        });
        let remote = Remote::new(mock.base_url.clone(), "tok".to_string()).expect("remote");
        let status = remote.status().await.expect("status");
        assert_eq!(status["health"]["version"], "9.9.9");
        assert_eq!(status["authenticated"], true);
        assert_eq!(status["url"], mock.base_url);
    }
}
