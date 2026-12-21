//! The dispatch path: one ordered pipeline from a tool name to a normalised
//! result, with every stage separately callable and separately testable.
//!
//! ```text
//!  DispatchRequest
//!        │
//!        +- 1. resolve      registry lookup            unknown tool ? Denied
//!        +- 2. validate     JSON Schema                bad args  ? Denied
//!        +- 3. capabilities grant check                 missing  ? Denied
//!        +- 4. scope        every path in the call      escape   ? Denied
//!        +- 5. claim        write lock, pre-write       conflict ? Denied
//!        +- 6. policy       rules + risk                Confirm  ? NeedsApproval
//!        +- 7. execute      injected executor           error    ? Failed
//!        +- 8. normalize    bounded {ok,output,truncated}
//! ```
//!
//! Every stage can only narrow the set of calls that run. That ordering is the
//! whole point: a cheap registry miss must not reach the database, and a
//! capability failure must never have claimed a lock first.
//!
//! # Why this exists instead of `swarm::tools::run_tool`
//!
//! `run_tool` has three properties the router refuses to inherit:
//!
//! * its final `match` arm answers `"Sub-agent completed operation: X."` for
//!   **any** name it does not know (`swarm/tools.rs:621`) — a hallucinated or
//!   mistyped tool reports success. Stage 1 denies instead.
//! * it has no policy stage of its own; it relies on every caller remembering
//!   to call `enforce_tool_gate` first. Stages 3–6 make that impossible to
//!   forget, because they live inside `dispatch`.
//! * it has no timeout and no cancellation. Stage 7 adds both.
//!
//! The executor is a **trait**, not a re-implementation of the 24 match arms.
//! `dispatch` never hardcodes `run_tool`: `LegacyExecutor` in [`testing`]
//! shows the shape of the adapter that will call it once the harness is ready.
//!
//! # Fail-closed posture
//!
//! * Unknown tool ? `Denied`. Never `Completed`.
//! * Anything the pipeline cannot prove safe ? `Denied` or `Failed`.
//! * An approval that is not resolved with `true` before its deadline ?
//!   `Denied`. [`ApprovalRegistry::await_decision`] returns `Err` on expiry, on
//!   an unknown id, and on a dropped receiver; all three are denials.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::claims::{normalize_resource, Claim, ClaimError, ClaimGuard, ClaimMode, ClaimStore};
use super::descriptor::{resolve_path, rule_resources, validate_arguments};
use super::policy::{
    approval_sentence, BoxFuture, LegacyGate, PolicyContext, PolicyDecision, PolicyEngine,
};
use super::registry::{AgentGrant, ToolRegistry};

// Re-exported for callers that only import the router.
pub use super::descriptor::{RiskLevel, ToolDescriptor};

// -- Cancellation -------------------------------------------------------------

/// A cooperative cancellation signal.
///
/// `tokio_util::sync::CancelToken` would do, but the router must not
/// force a dependency on it for one flag; this is the same three-line shape and
/// it composes with `tokio::select!` because [`CancelToken::cancelled`]
/// is a future.
#[derive(Clone, Default)]
pub struct CancelToken {
    inner: Arc<CancelInner>,
}

#[derive(Default)]
struct CancelInner {
    flag: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        CancelToken::default()
    }

    pub fn cancel(&self) {
        self.inner.flag.store(true, Ordering::SeqCst);
        self.inner.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.flag.load(Ordering::SeqCst)
    }

    /// Resolves once cancelled. A long-running executor should `select!` on
    /// this so a cancelled run stops doing work instead of being abandoned.
    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            let notified = self.inner.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

// -- Execution ----------------------------------------------------------------

/// Everything an executor is given. Passed by reference; the borrow lives as
/// long as the returned future.
pub struct ResolvedCall<'a> {
    pub descriptor: &'a ToolDescriptor,
    pub arguments: &'a Value,
    pub agent_id: &'a str,
    pub session_id: Option<&'a str>,
    pub sandbox_root: &'a str,
    pub working_dir: &'a str,
    /// Fires on timeout, cancellation or teardown. Executors must honour it for
    /// anything long-running.
    pub cancel: CancelToken,
}

impl<'a> ResolvedCall<'a> {
    pub fn tool(&self) -> &'a str {
        &self.descriptor.name
    }

    pub fn namespace(&self) -> String {
        self.descriptor.namespace()
    }
}

/// Why an execution failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouterError {
    /// The tool's `timeout_ms` elapsed.
    Timeout { timeout_ms: u64 },
    /// The run was cancelled.
    Cancelled,
    /// The tool itself failed.
    Executor { tool: String, error: String },
}

impl RouterError {
    pub fn executor(tool: impl Into<String>, error: impl Into<String>) -> Self {
        RouterError::Executor {
            tool: tool.into(),
            error: error.into(),
        }
    }
}

impl fmt::Display for RouterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouterError::Timeout { timeout_ms } => {
                write!(f, "timed out after {}ms", timeout_ms)
            }
            RouterError::Cancelled => write!(f, "cancelled"),
            RouterError::Executor { tool, error } => write!(f, "{} failed: {}", tool, error),
        }
    }
}

impl std::error::Error for RouterError {}

/// Performs the side effect.
///
/// Deliberately a trait with a boxed-future method rather than `async_trait`:
/// the backend does not depend on `async-trait`, and a hand-rolled
/// `Pin<Box<dyn Future>>` keeps it that way.
pub trait ToolExecutor: Send + Sync {
    fn execute<'a>(&'a self, call: ResolvedCall<'a>) -> BoxFuture<'a, Result<Value, RouterError>>;
}

/// The default executor: refuses everything.
///
/// A `Router` with no executor wired in must not be able to run a tool by
/// accident — the error says so.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnconfiguredExecutor;

impl ToolExecutor for UnconfiguredExecutor {
    fn execute<'a>(&'a self, _call: ResolvedCall<'a>) -> BoxFuture<'a, Result<Value, RouterError>> {
        Box::pin(async {
            Err(RouterError::Executor {
                tool: "<unconfigured>".to_string(),
                error: "no ToolExecutor is configured on this router".to_string(),
            })
        })
    }
}

// -- Request / outcome --------------------------------------------------------

/// One tool call, as handed to the router.
#[derive(Debug, Clone)]
pub struct DispatchRequest {
    pub agent_id: String,
    pub session_id: Option<String>,
    pub tool: String,
    pub arguments: Value,
    pub sandbox_root: String,
    pub working_dir: String,
    pub now_ms: u64,
    /// When set, a completed call with the same (agent, key) is replayed
    /// instead of executed again. A retried turn must not write a file twice.
    pub idempotency_key: Option<String>,
}

impl DispatchRequest {
    pub fn new(
        agent_id: impl Into<String>,
        tool: impl Into<String>,
        arguments: Value,
        sandbox_root: impl Into<String>,
        now_ms: u64,
    ) -> Self {
        let sandbox_root = sandbox_root.into();
        DispatchRequest {
            agent_id: agent_id.into(),
            session_id: None,
            tool: tool.into(),
            arguments,
            working_dir: sandbox_root.clone(),
            sandbox_root,
            now_ms,
            idempotency_key: None,
        }
    }

    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn with_working_dir(mut self, dir: impl Into<String>) -> Self {
        self.working_dir = dir.into();
        self
    }

    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// The `PolicyContext` for this call.
    pub fn context(&self, grant: AgentGrant) -> PolicyContext {
        // Built through the constructors rather than a struct literal so the
        // grant is reconciled with the request: `with_grant` copies `agent_id`,
        // `sandbox_root` and `working_dir` from here. A hand-built literal
        // would let a grant that knows nothing about the sandbox through to
        // the scope check, which then reads the scope against an empty root.
        let ctx = PolicyContext::new(
            self.agent_id.clone(),
            self.sandbox_root.clone(),
            self.now_ms,
        )
        .with_working_dir(self.working_dir.clone());
        ctx.with_session(self.session_id.clone().unwrap_or_default())
            .with_grant(grant)
    }
}

/// The result of a dispatch.
#[derive(Debug, Clone, PartialEq)]
pub enum DispatchOutcome {
    Completed {
        result: Value,
        duration_ms: u64,
    },
    Denied {
        reason: String,
    },
    NeedsApproval {
        approval_id: String,
        reason: String,
        preview: Option<String>,
    },
    Failed {
        error: String,
    },
}

impl DispatchOutcome {
    pub fn denied(reason: impl Into<String>) -> DispatchOutcome {
        DispatchOutcome::Denied {
            reason: reason.into(),
        }
    }

    pub fn failed(error: impl Into<String>) -> DispatchOutcome {
        DispatchOutcome::Failed {
            error: error.into(),
        }
    }

    pub fn is_completed(&self) -> bool {
        matches!(self, DispatchOutcome::Completed { .. })
    }

    pub fn is_denied(&self) -> bool {
        matches!(self, DispatchOutcome::Denied { .. })
    }

    pub fn is_terminal(&self) -> bool {
        !matches!(self, DispatchOutcome::NeedsApproval { .. })
    }

    /// Does the caller have to keep the turn open for a tool round trip?
    ///
    /// True for exactly one outcome: `NeedsApproval`. The call has *not*
    /// finished — it is suspended waiting for a human — so the harness must
    /// not feed a tool result to the model, must not count it as a completed
    /// turn, and must not advance `tool_call_id`. `Denied`, `Failed` and
    /// `Completed` are all final answers the model can be told about now.
    pub fn wants_tool_calls(&self) -> bool {
        matches!(self, DispatchOutcome::NeedsApproval { .. })
    }

    /// The result payload, when there is one.
    pub fn result(&self) -> Option<&Value> {
        match self {
            DispatchOutcome::Completed { result, .. } => Some(result),
            _ => None,
        }
    }

    /// Why this outcome happened, for logs.
    pub fn reason(&self) -> String {
        match self {
            DispatchOutcome::Completed { .. } => "completed".to_string(),
            DispatchOutcome::Denied { reason } => reason.clone(),
            DispatchOutcome::NeedsApproval { reason, .. } => reason.clone(),
            DispatchOutcome::Failed { error } => error.clone(),
        }
    }
}

// -- Result normalisation -----------------------------------------------------

/// Turns an executor's `Value` into a bounded `{ ok, output, truncated }`
/// envelope.
///
/// A model that can read 10 MB of tool output will: an unbounded result is a
/// context-window denial of service, and the file it came from is still on
/// disk. Truncation keeps head and tail so the useful parts of a long file
/// survive.
#[derive(Debug, Clone)]
pub struct ResultNormalizer {
    /// Maximum characters of `output`.
    pub max_chars: usize,
    /// Hard cap regardless of configuration.
    pub ceiling: usize,
}

impl Default for ResultNormalizer {
    fn default() -> Self {
        ResultNormalizer {
            max_chars: 20_000,
            ceiling: 200_000,
        }
    }
}

impl ResultNormalizer {
    pub fn new(max_chars: usize) -> Self {
        ResultNormalizer {
            max_chars: max_chars.min(ResultNormalizer::default().ceiling),
            ceiling: ResultNormalizer::default().ceiling,
        }
    }

    pub fn normalize(&self, value: Value) -> Value {
        let (output, truncated, original_chars) = match value {
            Value::String(s) => {
                let total = s.chars().count();
                if total <= self.max_chars {
                    (json!(s), false, total)
                } else {
                    (json!(bound_middle(&s, self.max_chars)), true, total)
                }
            }
            other => {
                let rendered =
                    serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string());
                let total = rendered.chars().count();
                if total <= self.max_chars {
                    (other, false, total)
                } else {
                    (json!(bound_middle(&rendered, self.max_chars)), true, total)
                }
            }
        };
        json!({
            "ok": true,
            "output": output,
            "truncated": truncated,
            "original_chars": original_chars,
        })
    }

    /// Normalise a failure into the same envelope so a caller never has to
    /// branch on the variant to find out what happened.
    pub fn normalize_error(&self, tool: &str, error: &RouterError) -> Value {
        json!({
            "ok": false,
            "output": format!("{} failed: {}", tool, error),
            "truncated": false,
            "original_chars": 0,
        })
    }
}

/// Head + tail truncation, so the beginning and the end of a long output both
/// survive.
pub fn bound_middle(s: &str, max: usize) -> String {
    let total = s.chars().count();
    if total <= max {
        return s.to_string();
    }
    if max < 16 {
        let head: String = s.chars().take(max).collect();
        return format!("{}…", head);
    }
    let head_len = max / 2;
    let tail_len = max - head_len;
    let head: String = s.chars().take(head_len).collect();
    let tail: String = s.chars().skip(total - tail_len).collect();
    format!(
        "{}\n… {} chars truncated …\n{}",
        head,
        total - head_len - tail_len,
        tail
    )
}

// -- Approvals ----------------------------------------------------------------

/// Default time a pending approval waits for a user. Mirrors
/// `permissions.rs::APPROVAL_TIMEOUT_MS`.
pub const DEFAULT_APPROVAL_TIMEOUT_MS: u64 = 120_000;
/// Default cap on simultaneously pending approvals. Mirrors
/// `permissions.rs::MAX_PENDING_APPROVALS`.
pub const DEFAULT_MAX_PENDING_APPROVALS: usize = 32;
/// Characters of arguments shipped with the request.
pub const APPROVAL_ARG_PREVIEW_CHARS: usize = 4_000;

/// A pending decision, as published to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub id: String,
    pub agent_id: String,
    pub session_id: Option<String>,
    pub tool: String,
    pub resource: String,
    /// Bounded copy of the arguments.
    pub arguments_preview: Value,
    /// Optional file diff preview for a mutation tool.
    pub preview: Option<String>,
    /// One-line human sentence for the modal.
    pub sentence: String,
    pub created_ms: u64,
    pub expires_ms: u64,
}

impl ApprovalRequest {
    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_ms
    }

    /// The JSON payload the frontend already knows how to render
    /// (`tool_approval_pending`).
    pub fn to_payload(&self, risk: RiskLevel) -> Value {
        json!({
            "type": "tool_approval_pending",
            "approval_id": self.id,
            "session_id": self.session_id,
            "tool": self.tool,
            "resource": self.resource,
            "risk": risk.as_str(),
            "reason": self.sentence,
            "arguments": self.arguments_preview,
            "preview": self.preview,
        })
    }
}

/// Why an approval interaction failed. All of these are denials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalError {
    /// No such approval, or it was already decided.
    Unknown(String),
    /// It waited too long.
    Expired(String),
    /// Too many pending; past the cap we deny.
    Saturated { limit: usize, tool: String },
    /// The registry has been shut down.
    Closed,
}

impl fmt::Display for ApprovalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApprovalError::Unknown(id) => {
                write!(f, "Unknown or already-decided approval: {}", id)
            }
            ApprovalError::Expired(id) => {
                write!(f, "Approval {} expired with no answer; denying", id)
            }
            ApprovalError::Saturated { limit, tool } => write!(
                f,
                "Too many approval requests in flight ({}); denying '{}'",
                limit, tool
            ),
            ApprovalError::Closed => write!(f, "approval registry is closed; denying"),
        }
    }
}

impl std::error::Error for ApprovalError {}

#[derive(Debug, Clone)]
struct PendingApproval {
    request: ApprovalRequest,
    risk: RiskLevel,
    decided: bool,
    approved: bool,
    /// Fingerprint of the (tool, arguments) pair this prompt was raised for.
    fingerprint: String,
}

/// A resolved approval, replayable for the retry that follows the prompt.
#[derive(Debug, Clone)]
struct ApprovedRecord {
    tool: String,
    /// What the user actually saw. An approval covers *this* call, not the tool
    /// name: approving `write_to_file src/a.rs` must not silently authorise a
    /// second `write_to_file src/b.rs`.
    fingerprint: String,
    /// The approval belongs to the agent that asked. Without this, one
    /// sub-agent's consent could carry another sub-agent's write.
    agent_id: String,
    expires_ms: u64,
}

#[derive(Debug, Default)]
struct ApprovalInner {
    pending: HashMap<String, PendingApproval>,
    approved: HashMap<String, ApprovedRecord>,
    next_id: u64,
}

/// Pending-approval registry with a bounded size and a deny-on-expiry clock.
pub struct ApprovalRegistry {
    inner: Mutex<ApprovalInner>,
    timeout_ms: u64,
    max_pending: usize,
}

impl fmt::Debug for ApprovalRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.lock();
        f.debug_struct("ApprovalRegistry")
            .field("pending", &inner.pending.len())
            .field("approved", &inner.approved.len())
            .field("timeout_ms", &self.timeout_ms)
            .field("max_pending", &self.max_pending)
            .finish()
    }
}

impl Default for ApprovalRegistry {
    fn default() -> Self {
        ApprovalRegistry::new(DEFAULT_APPROVAL_TIMEOUT_MS, DEFAULT_MAX_PENDING_APPROVALS)
    }
}

impl ApprovalRegistry {
    pub fn new(timeout_ms: u64, max_pending: usize) -> Self {
        ApprovalRegistry {
            inner: Mutex::new(ApprovalInner::default()),
            timeout_ms,
            max_pending,
        }
    }

    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    pub fn max_pending(&self) -> usize {
        self.max_pending
    }

    pub fn pending_count(&self) -> usize {
        self.inner.lock().pending.len()
    }

    /// Register a pending approval. Fails when the cap is reached — a runaway
    /// fan-out of sub-agents must not stack unbounded modals.
    ///
    /// Nine parameters because this is the single narrow waist every
    /// Confirm-class call funnels through; the alternative is a builder whose
    /// fields can be set in the wrong order, which is worse for a security
    /// boundary. Callers in this module use [`Router::policy_stage`]'s output
    /// directly, and the tests use the `testing` helpers.
    #[allow(clippy::too_many_arguments)]
    pub fn request(
        &self,
        agent_id: &str,
        session_id: Option<&str>,
        tool: &str,
        resource: &str,
        risk: RiskLevel,
        reason: &str,
        args: &Value,
        preview: Option<String>,
        now_ms: u64,
    ) -> Result<ApprovalRequest, ApprovalError> {
        let mut inner = self.inner.lock();
        // Sweep first: expired entries must not consume the cap.
        let deadline = now_ms.saturating_add(self.timeout_ms);
        let expired: Vec<String> = inner
            .pending
            .iter()
            .filter(|(_, p)| !p.decided && now_ms >= p.request.expires_ms)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            if let Some(mut p) = inner.pending.remove(&id) {
                // Fail closed: an expired request is recorded as denied.
                p.decided = true;
                p.approved = false;
                inner.approved.insert(
                    id.clone(),
                    ApprovedRecord {
                        tool: p.request.tool.clone(),
                        fingerprint: p.fingerprint.clone(),
                        agent_id: p.request.agent_id.clone(),
                        expires_ms: now_ms,
                    },
                );
            }
        }
        if inner.pending.len() >= self.max_pending {
            return Err(ApprovalError::Saturated {
                limit: self.max_pending,
                tool: tool.to_string(),
            });
        }
        inner.next_id += 1;
        let id = format!("apr-{:08x}", inner.next_id);
        let request = ApprovalRequest {
            id: id.clone(),
            agent_id: agent_id.to_string(),
            session_id: session_id.map(|s| s.to_string()),
            tool: tool.to_string(),
            resource: resource.to_string(),
            arguments_preview: bounded_arguments(args),
            preview,
            sentence: approval_sentence(tool, resource, reason),
            created_ms: now_ms,
            expires_ms: deadline,
        };
        let fingerprint = call_fingerprint(tool, args);
        inner.pending.insert(
            id,
            PendingApproval {
                request: request.clone(),
                risk,
                decided: false,
                approved: false,
                fingerprint,
            },
        );
        Ok(request)
    }

    /// Deliver a decision. Unknown, already-decided and cross-session ids are
    /// all errors: the waiting call is gone and must stay denied.
    pub fn resolve(
        &self,
        approval_id: &str,
        session_id: Option<&str>,
        approved: bool,
        now_ms: u64,
    ) -> Result<RiskLevel, ApprovalError> {
        let mut inner = self.inner.lock();
        let entry = inner
            .pending
            .get(approval_id)
            .ok_or_else(|| ApprovalError::Unknown(approval_id.to_string()))?;
        if entry.decided {
            return Err(ApprovalError::Unknown(approval_id.to_string()));
        }
        if let Some(session) = session_id {
            if let Some(owner) = &entry.request.session_id {
                if !owner.is_empty() && owner != session {
                    return Err(ApprovalError::Unknown(format!(
                        "{} (belongs to session {})",
                        approval_id, owner
                    )));
                }
            }
        }
        // Resolving a stale approval is a denial, not a grant.
        if now_ms >= entry.request.expires_ms {
            let entry = inner.pending.remove(approval_id).expect("entry just read");
            let mut decided = entry;
            decided.decided = true;
            decided.approved = false;
            return Err(ApprovalError::Expired(approval_id.to_string()));
        }
        let entry = inner.pending.remove(approval_id).expect("entry just read");
        let risk = entry.risk;
        if approved {
            inner.approved.insert(
                approval_id.to_string(),
                ApprovedRecord {
                    tool: entry.request.tool.clone(),
                    fingerprint: entry.fingerprint.clone(),
                    agent_id: entry.request.agent_id.clone(),
                    expires_ms: entry.request.expires_ms,
                },
            );
        }
        Ok(risk)
    }

    /// Was *this* call approved? Used by `Router::dispatch_approved` to skip the
    /// prompt on the retry.
    ///
    /// All four conditions must hold: the id exists, the agent matches, the tool
    /// and arguments are the ones the user saw, and the approval has not
    /// expired. A miss is a denial — the retry raises the prompt again rather
    /// than running something the user never agreed to.
    pub fn is_approved(
        &self,
        approval_id: &str,
        agent_id: &str,
        tool: &str,
        args: &Value,
        now_ms: u64,
    ) -> bool {
        let inner = self.inner.lock();
        match inner.approved.get(approval_id) {
            Some(record) => {
                now_ms < record.expires_ms
                    && record.tool == tool
                    && record.agent_id == agent_id
                    && record.fingerprint == call_fingerprint(tool, args)
            }
            None => false,
        }
    }

    pub fn get(&self, approval_id: &str) -> Option<ApprovalRequest> {
        self.inner
            .lock()
            .pending
            .get(approval_id)
            .map(|p| p.request.clone())
    }

    /// Every undecided request, oldest first.
    pub fn pending(&self, now_ms: u64) -> Vec<ApprovalRequest> {
        let inner = self.inner.lock();
        let mut out: Vec<ApprovalRequest> = inner
            .pending
            .values()
            .filter(|p| !p.decided)
            .map(|p| p.request.clone())
            .collect();
        out.sort_by_key(|r| (r.created_ms, r.id.clone()));
        out.retain(|r| now_ms < r.expires_ms);
        out
    }

    /// Deny everything pending for one agent. Used on abort.
    pub fn cancel_agent(&self, agent_id: &str) -> usize {
        let mut inner = self.inner.lock();
        let ids: Vec<String> = inner
            .pending
            .iter()
            .filter(|(_, p)| !p.decided && p.request.agent_id == agent_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            if let Some(mut p) = inner.pending.remove(id) {
                p.decided = true;
                p.approved = false;
            }
        }
        ids.len()
    }

    /// Deny everything pending for one session.
    pub fn cancel_session(&self, session_id: &str) -> usize {
        let mut inner = self.inner.lock();
        let ids: Vec<String> = inner
            .pending
            .iter()
            .filter(|(_, p)| !p.decided && p.request.session_id.as_deref() == Some(session_id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            if let Some(mut p) = inner.pending.remove(id) {
                p.decided = true;
                p.approved = false;
            }
        }
        ids.len()
    }

    /// Block until the user answers, or the deadline passes. Anything other
    /// than an explicit approval is an `Err`, which the caller denies on.
    ///
    /// The poll loop reads the real clock rather than the caller's `now_ms`:
    /// an async wait has no request-provided clock, and a wait that trusted a
    /// caller-supplied timestamp could be told the deadline is far away.
    pub async fn await_decision(&self, approval_id: &str) -> Result<RiskLevel, ApprovalError> {
        let risk = {
            let inner = self.inner.lock();
            let entry = inner
                .pending
                .get(approval_id)
                .ok_or_else(|| ApprovalError::Unknown(approval_id.to_string()))?;
            entry.risk
        };
        let wait_ms = self.timeout_ms;
        let polled = async {
            loop {
                {
                    let inner = self.inner.lock();
                    match inner.pending.get(approval_id) {
                        Some(entry) if entry.decided => {
                            return if entry.approved {
                                Ok(risk)
                            } else {
                                Err(ApprovalError::Unknown(approval_id.to_string()))
                            };
                        }
                        Some(entry) => {
                            if chrono_now_ms() >= entry.request.expires_ms {
                                return Err(ApprovalError::Expired(approval_id.to_string()));
                            }
                        }
                        None => return Err(ApprovalError::Unknown(approval_id.to_string())),
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        };
        match tokio::time::timeout(Duration::from_millis(wait_ms.max(1)), polled).await {
            Ok(result) => result,
            Err(_) => Err(ApprovalError::Expired(approval_id.to_string())),
        }
    }
}

/// Wall clock in milliseconds. Used only by the async approval wait, which has
/// no request-provided clock of its own.
fn chrono_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Bounded copy of the arguments shipped to the UI.
fn bounded_arguments(args: &Value) -> Value {
    let rendered = serde_json::to_string_pretty(args).unwrap_or_else(|_| args.to_string());
    if rendered.chars().count() <= APPROVAL_ARG_PREVIEW_CHARS {
        return args.clone();
    }
    json!(bound_middle(&rendered, APPROVAL_ARG_PREVIEW_CHARS))
}

// -- Router -------------------------------------------------------------------

#[derive(Debug, Clone)]
struct IdempotencyRecord {
    fingerprint: String,
    outcome: DispatchOutcome,
    stored_ms: u64,
}

/// The façade: registry + policy + claims + approvals + executor.
pub struct Router {
    registry: Arc<ToolRegistry>,
    policy: Arc<PolicyEngine>,
    claims: Arc<dyn ClaimStore>,
    approvals: Arc<ApprovalRegistry>,
    executor: Arc<dyn ToolExecutor>,
    normalizer: Arc<ResultNormalizer>,
    idempotency: Arc<Mutex<HashMap<String, IdempotencyRecord>>>,
    /// How many completed idempotency records to keep.
    idempotency_capacity: usize,
}

impl fmt::Debug for Router {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("tools", &self.registry.len())
            .field("policy", &self.policy)
            .field("claims", &self.claims.count(0))
            .field("pending_approvals", &self.approvals.pending_count())
            .finish()
    }
}

impl Router {
    pub fn new(
        registry: Arc<ToolRegistry>,
        policy: Arc<PolicyEngine>,
        claims: Arc<dyn ClaimStore>,
        approvals: Arc<ApprovalRegistry>,
        executor: Arc<dyn ToolExecutor>,
    ) -> Self {
        Router {
            registry,
            policy,
            claims,
            approvals,
            executor,
            normalizer: Arc::new(ResultNormalizer::default()),
            idempotency: Arc::new(Mutex::new(HashMap::new())),
            idempotency_capacity: 256,
        }
    }

    pub fn registry(&self) -> &Arc<ToolRegistry> {
        &self.registry
    }

    pub fn policy(&self) -> &Arc<PolicyEngine> {
        &self.policy
    }

    pub fn claims(&self) -> &Arc<dyn ClaimStore> {
        &self.claims
    }

    pub fn approvals(&self) -> &Arc<ApprovalRegistry> {
        &self.approvals
    }

    pub fn executor(&self) -> &Arc<dyn ToolExecutor> {
        &self.executor
    }

    /// Mutable slot for the executor, so a harness can rebuild it when the MCP
    /// manager changes without rebuilding the whole router.
    pub fn executor_slot(&mut self) -> &mut Arc<dyn ToolExecutor> {
        &mut self.executor
    }

    pub fn normalizer(&self) -> &ResultNormalizer {
        &self.normalizer
    }

    pub fn with_normalizer(mut self, normalizer: ResultNormalizer) -> Self {
        self.normalizer = Arc::new(normalizer);
        self
    }

    /// Replace the result normalizer in place.
    pub fn set_normalizer(&mut self, normalizer: ResultNormalizer) {
        self.normalizer = Arc::new(normalizer);
    }

    // -- stages ---------------------------------------------------------------

    /// **Stage 1.** Resolve the name.
    ///
    /// An unknown tool is a denial, full stop. `swarm/tools.rs:621` answers
    /// `"Sub-agent completed operation: X."` for names it does not know, which
    /// is how a hallucinated tool call has been reporting success; this stage
    /// is the opposite of that.
    pub fn resolve_stage(&self, tool: &str) -> Result<ToolDescriptor, DispatchOutcome> {
        if tool.trim().is_empty() {
            return Err(DispatchOutcome::denied("no tool name was given"));
        }
        match self.registry.get(tool) {
            Some(descriptor) if descriptor.enabled => Ok(descriptor),
            Some(_) => Err(DispatchOutcome::denied(format!(
                "tool '{}' is registered but disabled",
                tool
            ))),
            None => {
                // A near-miss is a model typo, not an attack; name the
                // alternatives so the error is actionable.
                let candidates = self.suggest(tool, 3);
                Err(DispatchOutcome::denied(if candidates.is_empty() {
                    format!("unknown tool '{}'", tool)
                } else {
                    format!(
                        "unknown tool '{}'; did you mean {}?",
                        tool,
                        candidates.join(", ")
                    )
                }))
            }
        }
    }

    /// Cheap name suggestions: shared prefix, substring or adjacent transposition,
    /// then shared prefix length.
    pub fn suggest(&self, tool: &str, limit: usize) -> Vec<String> {
        let needle = tool.to_ascii_lowercase();
        let mut scored: Vec<(u32, String)> = self
            .registry
            .names()
            .into_iter()
            .filter_map(|name| {
                let lower = name.to_ascii_lowercase();
                let score = if lower == needle {
                    0
                } else if lower.starts_with(&needle) || needle.starts_with(&lower) {
                    1
                } else if lower.contains(&needle)
                    || needle.contains(&lower)
                    || Self::is_adjacent_transposition(&lower, &needle)
                {
                    2
                } else {
                    let shared = lower
                        .chars()
                        .zip(needle.chars())
                        .take_while(|(a, b)| a == b)
                        .count();
                    if shared >= 3 {
                        3
                    } else {
                        return None;
                    }
                };
                Some((score, name))
            })
            .collect();
        scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().take(limit).map(|(_, n)| n).collect()
    }

    /// Whether `b` is `a` with exactly one pair of adjacent characters swapped.
    ///
    /// Swapping two neighbouring letters is the single most common way a model
    /// mistypes a tool name (`wrtie_to_file`), and it is invisible to both the
    /// prefix and the substring heuristics. One pass, no allocation beyond the
    /// two `Vec<char>`s, and it never reports a *different* word as a match:
    /// every other position has to match exactly.
    pub fn is_adjacent_transposition(a: &str, b: &str) -> bool {
        Self::is_adjacent_transposition_impl(a, b)
    }

    fn is_adjacent_transposition_impl(a: &str, b: &str) -> bool {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        if a.len() != b.len() || a.len() < 2 {
            return false;
        }
        let mut i = 0;
        while i < a.len() {
            if a[i] == b[i] {
                i += 1;
                continue;
            }
            // The one mismatching position must be the first half of a swap …
            if i + 1 >= a.len() || a[i] != b[i + 1] {
                return false;
            }
            // … and the next must be its partner. Anything beyond one swap is a
            // different word.
            if a[i + 1] != b[i] {
                return false;
            }
            i += 2;
        }
        true
    }

    /// **Stage 2.** Validate the arguments against the descriptor's schema.
    pub fn validate_stage(&self, descriptor: &ToolDescriptor, args: &Value) -> Result<(), String> {
        validate_arguments(&descriptor.parameters, args).map_err(|errors| {
            format!(
                "invalid arguments for '{}': {}",
                descriptor.name,
                errors.join("; ")
            )
        })
    }

    /// **Stage 3.** Capability check against the grant.
    pub fn capability_stage(
        &self,
        descriptor: &ToolDescriptor,
        ctx: &PolicyContext,
    ) -> Result<(), String> {
        let missing = ctx.grant.missing_capabilities(descriptor);
        if missing.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = missing.iter().map(|c| c.to_string()).collect();
        Err(format!(
            "agent '{}' lacks the capabilities {} required by '{}'",
            ctx.agent_id,
            names.join(", "),
            descriptor.name
        ))
    }

    /// **Stage 4.** Sandbox scope for every path the call names.
    ///
    /// Delegates to the engine's [`ScopeChecker`] so there is one path
    /// judgement in the process. See `policy::ScopeChecker` for why the router
    /// does not call `agent_tools::check_scope` directly.
    pub fn scope_stage(
        &self,
        descriptor: &ToolDescriptor,
        args: &Value,
        ctx: &PolicyContext,
    ) -> Result<(), String> {
        for path in super::descriptor::tool_paths(args) {
            if let Err(e) = self.policy.scope_checker().check(&path, &ctx.sandbox_root) {
                return Err(format!(
                    "Blocked: {} (path: {}, tool: {})",
                    e, path, descriptor.name
                ));
            }
        }
        // A scoped tool also has to be *entered* from inside the scope.
        if let Some(scope) = &descriptor.scope {
            let working = if ctx.working_dir.trim().is_empty() {
                ctx.sandbox_root.clone()
            } else {
                ctx.working_dir.clone()
            };
            if !ctx.grant.in_scope(descriptor) {
                return Err(format!(
                    "Blocked: '{}' is scoped to '{}' but the agent works in '{}'",
                    descriptor.name, scope, working
                ));
            }
        }
        Ok(())
    }

    /// **Stage 5.** Take the write claim. Runs *before* the policy stage so a
    /// conflict is reported without a modal, and *after* scope so an
    /// out-of-sandbox path never becomes a claim key.
    pub fn claim_stage(
        &self,
        descriptor: &ToolDescriptor,
        args: &Value,
        ctx: &PolicyContext,
    ) -> Result<Option<ClaimGuard>, String> {
        let raw = match descriptor.claim_resource(args) {
            Some(r) => r,
            None => return Ok(None),
        };
        let resource = normalize_resource(&resolve_path(&ctx.sandbox_root, &raw));
        let claim = Claim::new(
            ctx.agent_id.clone(),
            resource.clone(),
            ClaimMode::Exclusive,
            ctx.now_ms,
        );
        match self.claims.acquire(claim, ctx.now_ms) {
            Ok(claim) => Ok(Some(ClaimGuard::new(
                self.claims.clone(),
                &ctx.agent_id,
                vec![claim.resource],
            ))),
            Err(ClaimError::Conflict(conflict)) => Err(format!(
                "resource conflict: {} (agent '{}')",
                conflict, ctx.agent_id
            )),
            Err(ClaimError::TableFull { limit }) => Err(format!(
                "claim table is full ({} claims); refusing to write '{}' without a lock",
                limit, resource
            )),
            Err(ClaimError::EmptyResource) => Err(format!(
                "tool '{}' named an empty resource to claim",
                descriptor.name
            )),
        }
    }

    /// **Stage 6.** Rules + risk. `explicit_allow` comes from a saved allow
    /// rule or a resolved approval.
    pub fn policy_stage(
        &self,
        descriptor: &ToolDescriptor,
        args: &Value,
        ctx: &PolicyContext,
        explicit_allow: bool,
    ) -> PolicyDecision {
        self.policy
            .evaluate_descriptor(descriptor, args, ctx, explicit_allow)
    }

    /// Stage 6, honouring `GateAuthority::Legacy`.
    ///
    /// `policy_stage` is the synchronous path: it applies the router's own rules
    /// and risk classification and nothing else. When a `LegacyGate` is
    /// installed — which is how the harness is wired, so that
    /// `agent::permissions::enforce_tool_gate` stays the thing that decides
    /// whether the user is prompted — that gate has to be consulted *first* and
    /// its verdict is final. Otherwise the router denies every call the existing
    /// gate already approved, which is what happened when `dispatch_inner`
    /// called `policy_stage` directly.
    pub async fn policy_stage_with_legacy(
        &self,
        descriptor: &ToolDescriptor,
        args: &Value,
        ctx: &PolicyContext,
        explicit_allow: bool,
    ) -> PolicyDecision {
        // With no gate installed this is exactly `policy_stage`, so a router
        // built for tests or a dry run behaves identically.
        if !self.policy.has_legacy_gate() {
            return self.policy_stage(descriptor, args, ctx, explicit_allow);
        }
        self.policy
            .evaluate_with_legacy(&descriptor.name, args, ctx, explicit_allow)
            .await
    }

    /// **Stage 7.** Execute, with a timeout and a cancellation signal.
    pub async fn execute_stage(
        &self,
        descriptor: &ToolDescriptor,
        args: &Value,
        ctx: &PolicyContext,
        cancel: CancelToken,
    ) -> Result<(Value, u64), DispatchOutcome> {
        if cancel.is_cancelled() {
            return Err(DispatchOutcome::failed(format!(
                "cancelled before executing '{}'",
                descriptor.name
            )));
        }
        let started = Instant::now();
        let call = ResolvedCall {
            descriptor,
            arguments: args,
            agent_id: &ctx.agent_id,
            session_id: ctx.session_id.as_deref(),
            sandbox_root: &ctx.sandbox_root,
            working_dir: &ctx.working_dir,
            cancel: cancel.clone(),
        };
        let future = self.executor.execute(call);
        tokio::pin!(future);
        let result = tokio::select! {
            biased;
            outcome = &mut future => outcome,
            _ = cancel.cancelled() => Err(RouterError::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(descriptor.timeout_ms)) => {
                Err(RouterError::Timeout { timeout_ms: descriptor.timeout_ms })
            }
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        result
            .map(|value| (value, duration_ms))
            .map_err(|error| DispatchOutcome::failed(format!("{}: {}", descriptor.name, error)))
    }

    /// **Stage 8.** Bound the result.
    pub fn normalize_stage(&self, value: Value) -> Value {
        self.normalizer.normalize(value)
    }

    // -- the pipeline ---------------------------------------------------------

    /// Run the full pipeline. Stage functions are called in order and each one
    /// can only narrow the call.
    pub async fn dispatch(
        &self,
        req: &DispatchRequest,
        grant: AgentGrant,
        cancel: CancelToken,
    ) -> DispatchOutcome {
        self.dispatch_inner(req, grant, cancel, None).await
    }

    /// As [`Router::dispatch`], but treating an already-approved approval id as
    /// the user's answer to the prompt it raised. This is the handshake: stage 6
    /// returns `NeedsApproval`, the UI answers, the caller re-dispatches with the
    /// id.
    pub async fn dispatch_approved(
        &self,
        req: &DispatchRequest,
        grant: AgentGrant,
        cancel: CancelToken,
        approval_id: &str,
    ) -> DispatchOutcome {
        self.dispatch_inner(req, grant, cancel, Some(approval_id))
            .await
    }

    async fn dispatch_inner(
        &self,
        req: &DispatchRequest,
        grant: AgentGrant,
        cancel: CancelToken,
        approval_id: Option<&str>,
    ) -> DispatchOutcome {
        // 1. Resolve.
        let descriptor = match self.resolve_stage(&req.tool) {
            Ok(d) => d,
            Err(outcome) => return outcome,
        };

        // Idempotency: a replayed call returns the recorded outcome instead of
        // writing the file a second time.
        if let Some(key) = &req.idempotency_key {
            if let Some(record) = self
                .idempotency
                .lock()
                .get(&idempotency_id(&req.agent_id, key))
                .cloned()
            {
                if record.fingerprint == request_fingerprint(req)
                    && matches!(record.outcome, DispatchOutcome::Completed { .. })
                {
                    return record.outcome;
                }
            }
        }

        let ctx = req.context(grant);

        // 2. Schema.
        if let Err(reason) = self.validate_stage(&descriptor, &req.arguments) {
            return DispatchOutcome::denied(reason);
        }
        // 3. Capabilities.
        if let Err(reason) = self.capability_stage(&descriptor, &ctx) {
            return DispatchOutcome::denied(reason);
        }
        // 4. Scope.
        if let Err(reason) = self.scope_stage(&descriptor, &req.arguments, &ctx) {
            return DispatchOutcome::denied(reason);
        }
        // 5. Claim (before any write, before the modal).
        let guard = match self.claim_stage(&descriptor, &req.arguments, &ctx) {
            Ok(guard) => guard,
            Err(reason) => return DispatchOutcome::denied(reason),
        };
        // 6. Policy.
        let explicit_allow = approval_id
            .map(|id| {
                self.approvals.is_approved(
                    id,
                    &req.agent_id,
                    &descriptor.name,
                    &req.arguments,
                    req.now_ms,
                )
            })
            .unwrap_or(false);
        match self
            .policy_stage_with_legacy(&descriptor, &req.arguments, &ctx, explicit_allow)
            .await
        {
            PolicyDecision::Deny { reason, .. } => return DispatchOutcome::denied(reason),
            PolicyDecision::Confirm { reason, preview } => {
                // Release the claim before suspending: holding a lock while a
                // modal is open would let one prompt deadlock a whole DAG.
                drop(guard);
                let resource = rule_resources(&descriptor.name, &req.arguments, &req.sandbox_root)
                    .into_iter()
                    .find(|r| r != &descriptor.name)
                    .unwrap_or_else(|| descriptor.name.clone());
                let risk = self
                    .policy
                    .classifier()
                    .classify(&descriptor, &req.arguments, &req.sandbox_root)
                    .0;
                return match self.approvals.request(
                    &req.agent_id,
                    req.session_id.as_deref(),
                    &descriptor.name,
                    &resource,
                    risk,
                    &reason,
                    &req.arguments,
                    preview,
                    req.now_ms,
                ) {
                    Ok(request) => DispatchOutcome::NeedsApproval {
                        approval_id: request.id,
                        reason: request.sentence,
                        preview: request.preview,
                    },
                    Err(e) => DispatchOutcome::denied(e.to_string()),
                };
            }
            PolicyDecision::Allow => {}
        }

        // 7. Execute.
        let (value, duration_ms) = match self
            .execute_stage(&descriptor, &req.arguments, &ctx, cancel)
            .await
        {
            Ok(pair) => pair,
            Err(outcome) => {
                // The guard releases the claim on the way out.
                drop(guard);
                return outcome;
            }
        };
        drop(guard);

        // 8. Normalise.
        let outcome = DispatchOutcome::Completed {
            result: self.normalize_stage(value),
            duration_ms,
        };
        self.remember_idempotency(req, &outcome);
        outcome
    }

    fn remember_idempotency(&self, req: &DispatchRequest, outcome: &DispatchOutcome) {
        let Some(key) = &req.idempotency_key else {
            return;
        };
        let mut map = self.idempotency.lock();
        if map.len() >= self.idempotency_capacity {
            // Crude eviction: drop the oldest half. Idempotency is a safety net
            // for retries, not an audit log.
            let mut entries: Vec<(String, u64)> =
                map.iter().map(|(k, v)| (k.clone(), v.stored_ms)).collect();
            entries.sort_by_key(|(_, ms)| *ms);
            let drop_count = self.idempotency_capacity / 2;
            for (key, _) in entries.into_iter().take(drop_count) {
                map.remove(&key);
            }
        }
        map.insert(
            idempotency_id(&req.agent_id, key),
            IdempotencyRecord {
                fingerprint: request_fingerprint(req),
                outcome: outcome.clone(),
                stored_ms: req.now_ms,
            },
        );
    }

    /// Claims held by one agent, for the DAG scheduler to inspect before it
    /// starts a node.
    pub fn held_by(&self, agent_id: &str, now_ms: u64) -> Vec<Claim> {
        self.claims.held_by(agent_id, now_ms)
    }

    /// Could this agent write here right now?
    pub fn may_proceed(
        &self,
        agent_id: &str,
        resource: &str,
        sandbox_root: &str,
        mode: ClaimMode,
        now_ms: u64,
    ) -> Result<(), super::claims::ClaimConflict> {
        let resolved = normalize_resource(&resolve_path(sandbox_root, resource));
        self.claims.may_proceed(agent_id, &resolved, mode, now_ms)
    }

    /// Release every claim and approval for one agent. Call it when a run ends,
    /// aborts or is superseded.
    pub fn release_agent(&self, agent_id: &str) -> (usize, usize) {
        (
            self.claims.release_all(agent_id),
            self.approvals.cancel_agent(agent_id),
        )
    }
}

/// Identity of one tool call, as the approval handshake sees it: the tool plus
/// its arguments, rendered canonically.
///
/// Not a security boundary — it is compared in-process, in the same registry
/// that produced it, so a stable-enough digest is all that is needed. It is
/// deliberately *not* a MAC: nothing outside this process can influence the
/// comparison, and a hash collision would at worst re-raise a prompt.
fn call_fingerprint(tool: &str, args: &Value) -> String {
    format!(
        "{}|{}",
        tool,
        serde_json::to_string(args).unwrap_or_default()
    )
}

fn idempotency_id(agent_id: &str, key: &str) -> String {
    format!("{}::{}", agent_id, key)
}

/// Debug-grade fingerprint of a call: enough to notice that a retry is the
/// same call, not a security boundary.
fn request_fingerprint(req: &DispatchRequest) -> String {
    format!(
        "{}|{}|{}",
        req.tool,
        req.sandbox_root,
        serde_json::to_string(&req.arguments).unwrap_or_default()
    )
}

/// Process-unique, monotonically increasing counter for ids that must not
/// collide across threads.
pub fn next_sequence() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

// -- Testing ------------------------------------------------------------------

/// Test scaffolding, shipped unconditionally because the harness's own
/// integration tests and any future dry-run mode need it.
pub mod testing {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use std::time::Duration as StdDuration;

    /// A [`LegacyGate`] that answers a fixed verdict and counts what it saw.
    ///
    /// Stands in for `agent::permissions::enforce_tool_gate` so the deferral
    /// path can be exercised without a live permission store.
    pub struct StubGate {
        approve: bool,
        pub calls: StdMutex<Vec<String>>,
    }

    impl StubGate {
        pub fn new(approve: bool) -> Self {
            Self {
                approve,
                calls: StdMutex::new(Vec::new()),
            }
        }

        pub fn call_count(&self) -> usize {
            self.calls.lock().map(|c| c.len()).unwrap_or(0)
        }
    }

    impl LegacyGate for StubGate {
        fn enforce<'a>(
            &'a self,
            tool: &'a str,
            _args: &'a Value,
            _sandbox_root: &'a str,
            _session_id: Option<&'a str>,
        ) -> BoxFuture<'a, Result<(), String>> {
            Box::pin(async move {
                if let Ok(mut calls) = self.calls.lock() {
                    calls.push(tool.to_string());
                }
                if self.approve {
                    Ok(())
                } else {
                    Err("denied by the existing tool gate".to_string())
                }
            })
        }
    }

    /// Records what it was asked to run and answers with a canned response.
    pub struct MockExecutor {
        pub calls: StdMutex<Vec<(String, Value)>>,
        /// `Some(ok)` runs instantly; `None` sleeps `delay_ms` then returns
        /// `response`.
        pub response: Option<Result<Value, RouterError>>,
        pub delay_ms: u64,
        /// When true, the executor polls the cancellation token and gives up.
        pub honour_cancellation: bool,
    }

    impl fmt::Debug for MockExecutor {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("MockExecutor")
                .field("calls", &self.calls.lock().map(|c| c.len()).unwrap_or(0))
                .field("delay_ms", &self.delay_ms)
                .field("honour_cancellation", &self.honour_cancellation)
                .finish()
        }
    }

    impl Default for MockExecutor {
        fn default() -> Self {
            MockExecutor::ok(json!({ "content": "hello" }))
        }
    }

    impl MockExecutor {
        pub fn ok(response: Value) -> Self {
            MockExecutor {
                calls: StdMutex::new(Vec::new()),
                response: Some(Ok(response)),
                delay_ms: 0,
                honour_cancellation: false,
            }
        }

        pub fn failing(error: &str) -> Self {
            MockExecutor {
                calls: StdMutex::new(Vec::new()),
                response: Some(Err(RouterError::executor("mock", error))),
                delay_ms: 0,
                honour_cancellation: false,
            }
        }

        /// Takes `delay_ms` before answering.
        pub fn slow(mut self, delay_ms: u64) -> Self {
            self.delay_ms = delay_ms;
            self
        }

        pub fn honour_cancellation(mut self) -> Self {
            self.honour_cancellation = true;
            self
        }

        pub fn call_count(&self) -> usize {
            self.calls.lock().map(|c| c.len()).unwrap_or(0)
        }

        pub fn last_args(&self) -> Option<Value> {
            self.calls
                .lock()
                .ok()
                .and_then(|c| c.last().map(|(_, a)| a.clone()))
        }
    }

    impl ToolExecutor for MockExecutor {
        fn execute<'a>(
            &'a self,
            call: ResolvedCall<'a>,
        ) -> BoxFuture<'a, Result<Value, RouterError>> {
            let response = self.response.clone();
            let delay = self.delay_ms;
            let honour = self.honour_cancellation;
            if let Ok(mut calls) = self.calls.lock() {
                calls.push((call.descriptor.name.clone(), call.arguments.clone()));
            }
            Box::pin(async move {
                let work = async {
                    if delay > 0 {
                        if honour {
                            tokio::select! {
                                _ = tokio::time::sleep(StdDuration::from_millis(delay)) => {}
                                _ = call.cancel.cancelled() => {
                                    return Err(RouterError::Cancelled)
                                }
                            }
                        } else {
                            tokio::time::sleep(StdDuration::from_millis(delay)).await;
                        }
                    } else if honour && call.cancel.is_cancelled() {
                        return Err(RouterError::Cancelled);
                    }
                    match response {
                        Some(Ok(value)) => Ok(value),
                        Some(Err(e)) => Err(e),
                        None => Ok(Value::Null),
                    }
                };
                work.await
            })
        }
    }

    /// Adapter shape for the legacy executor: a closure over
    /// `swarm::tools::run_tool`. Nothing here references the real function —
    /// wiring it up is a one-line change in the harness, and doing it here
    /// would make this module depend on the swarm tool loop.
    pub struct LegacyExecutor<F>
    where
        F: Fn(&str, &Value, &str) -> BoxFuture<'static, Result<Value, String>> + Send + Sync,
    {
        run: F,
    }

    impl<F> LegacyExecutor<F>
    where
        F: Fn(&str, &Value, &str) -> BoxFuture<'static, Result<Value, String>> + Send + Sync,
    {
        pub fn new(run: F) -> Self {
            LegacyExecutor { run }
        }
    }

    impl<F> ToolExecutor for LegacyExecutor<F>
    where
        F: Fn(&str, &Value, &str) -> BoxFuture<'static, Result<Value, String>> + Send + Sync,
    {
        fn execute<'a>(
            &'a self,
            call: ResolvedCall<'a>,
        ) -> BoxFuture<'a, Result<Value, RouterError>> {
            let tool = call.descriptor.name.clone();
            let args = call.arguments.clone();
            let root = call.sandbox_root.to_string();
            let run = &self.run;
            Box::pin(async move {
                run(&tool, &args, &root)
                    .await
                    .map_err(|e| RouterError::executor(tool, e))
            })
        }
    }
}

// -- Tests --------------------------------------------------------------------

#[cfg(test)]
mod tests {
    // `policy` is a sibling module declared in `crate::router`, not in this
    // file, so the path from inside `router::tests` goes up two levels.
    use super::testing::MockExecutor;
    use super::*;
    use crate::router::descriptor::Capability;
    use crate_test_support::{grant_all, read_descriptor, write_descriptor, RouterHarness};

    #[tokio::test]
    async fn happy_path_completes_and_normalises() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        h.allow("write_to_file");
        let req = DispatchRequest::new(
            "a1",
            "write_to_file",
            json!({ "path": "src/a.rs", "content": "fn main() {}" }),
            "/repo",
            1_000,
        )
        .with_session("s1");
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        match &outcome {
            DispatchOutcome::Completed {
                result,
                duration_ms,
            } => {
                assert_eq!(result["ok"], json!(true));
                assert_eq!(result["output"], json!({ "content": "hello" }));
                assert_eq!(result["truncated"], json!(false));
                // `original_chars` reports the size of the tool's own output,
                // before shaping — not a constant.
                assert_eq!(
                    result["original_chars"],
                    json!(serde_json::to_string_pretty(&json!({ "content": "hello" }))
                        .unwrap()
                        .chars()
                        .count()),
                    "unexpected shape: {}",
                    result
                );
                let _ = duration_ms;
            }
            other => panic!("expected completion, got {:?}", other),
        }
        assert!(outcome.is_completed());
        assert!(!outcome.wants_tool_calls());
        assert!(outcome.is_terminal());
        assert_eq!(h.call_count(), 1);
    }

    /// The regression this file exists for: `dispatch_inner` used to call the
    /// synchronous `policy_stage`, which never consults an installed
    /// `LegacyGate`. With `GateAuthority::Legacy` the router then applied its
    /// own (empty) rules, saw `Confirm` on every non-read tool, and returned
    /// `NeedsApproval` — which the harness turns into a hard denial. The effect
    /// was that the agent could not write a file, run a command, delegate, or
    /// call any MCP tool.
    ///
    /// An approving gate must therefore let the call through, and a denying
    /// gate must block it.
    #[tokio::test]
    async fn legacy_gate_approval_defers_to_the_existing_gate() {
        // --- gate approves ---
        let h = RouterHarness::with_legacy_gate(Arc::new(testing::MockExecutor::default()), true);
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        let req = DispatchRequest::new(
            "a1",
            "write_to_file",
            json!({ "path": "a.rs", "content": "x" }),
            "/repo",
            1_000,
        );
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;

        // The gate ran, and its approval stood: no NeedsApproval, no denial.
        assert!(
            matches!(outcome, DispatchOutcome::Completed { .. }),
            "an approving legacy gate must let the call through, got {:?}",
            outcome
        );
        assert_eq!(h.call_count(), 1, "the executor must have run once");

        // --- gate denies ---
        let h = RouterHarness::with_legacy_gate(Arc::new(testing::MockExecutor::default()), false);
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        let req = DispatchRequest::new(
            "a1",
            "write_to_file",
            json!({ "path": "a.rs", "content": "x" }),
            "/repo",
            1_000,
        );
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;

        assert!(
            matches!(outcome, DispatchOutcome::Denied { .. }),
            "a denying legacy gate must block the call, got {:?}",
            outcome
        );
        assert_eq!(h.call_count(), 0, "the executor must not run");
    }

    /// The deferral must not weaken anything: a tool the router itself refuses
    /// (capability, scope, unknown name) is still refused even when the legacy
    /// gate approved, because those stages run before policy.
    #[tokio::test]
    async fn legacy_gate_approval_does_not_bypass_earlier_stages() {
        let h = RouterHarness::with_legacy_gate(Arc::new(testing::MockExecutor::default()), true);
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();

        // Unknown tool: stage 1, before policy ever runs.
        let req = DispatchRequest::new("a1", "view_fil", json!({}), "/repo", 1_000);
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        assert!(
            matches!(outcome, DispatchOutcome::Denied { .. }),
            "an approving gate must not rescue an unknown tool, got {:?}",
            outcome
        );

        // Missing capability: stage 3.
        let req = DispatchRequest::new(
            "a1",
            "view_file",
            json!({ "path": "a.rs", "content": "x" }),
            "/repo",
            1_000,
        );
        let no_caps = AgentGrant::new("a1")
            .with_sandbox_root("/repo")
            .with_working_dir("/repo");
        let outcome = h.router.dispatch(&req, no_caps, CancelToken::new()).await;
        assert!(
            matches!(outcome, DispatchOutcome::Denied { .. }),
            "an approving gate must not rescue a capability denial, got {:?}",
            outcome
        );
        assert_eq!(h.call_count(), 0, "the executor must not run");
    }

    #[tokio::test]
    async fn unknown_tool_is_denied_not_completed() {
        let h = RouterHarness::new();
        // The tool the model truncated.
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        let req = DispatchRequest::new("a1", "write_to_fil", json!({}), "/repo", 1_000);
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        match &outcome {
            DispatchOutcome::Denied { reason } => {
                assert!(reason.contains("unknown tool"), "{}", reason);
                assert!(reason.contains("write_to_file"), "suggests: {}", reason);
            }
            other => panic!("an unknown tool must be denied, got {:?}", other),
        }
        assert!(!outcome.is_completed(), "must never report success");
        assert_eq!(h.call_count(), 0, "the executor must not run");
    }

    #[tokio::test]
    async fn empty_and_disabled_tools_are_denied() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(read_descriptor("view_file").disable())
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "   ", json!({}), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(outcome.reason().contains("no tool name"), "{:?}", outcome);

        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(outcome.reason().contains("disabled"), "{:?}", outcome);
    }

    #[tokio::test]
    async fn schema_invalid_arguments_are_denied_before_execution() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        // `path` must be a string.
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": 42 }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(outcome.is_denied(), "{:?}", outcome);
        assert!(
            outcome.reason().contains("expected type string"),
            "{:?}",
            outcome
        );

        // Missing required property.
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({}), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(
            outcome.reason().contains("missing required property"),
            "{:?}",
            outcome
        );

        // Non-object arguments.
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!("src/a.rs"), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(outcome.reason().contains("JSON object"), "{:?}", outcome);
        assert_eq!(h.call_count(), 0);
    }

    #[tokio::test]
    async fn missing_capability_is_denied() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        // A reader grant cannot write.
        let grant = AgentGrant::new("a1").with_capability(Capability::ReadFiles);
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new(
                    "a1",
                    "write_to_file",
                    json!({ "path": "src/a.rs", "content": "x" }),
                    "/repo",
                    1,
                ),
                grant,
                CancelToken::new(),
            )
            .await;
        assert!(outcome.is_denied(), "{:?}", outcome);
        assert!(outcome.reason().contains("modify_files"), "{:?}", outcome);
        assert_eq!(h.call_count(), 0);
    }

    #[tokio::test]
    async fn path_escape_is_denied() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        for path in ["../outside.txt", "/etc/passwd", "src/../../etc/passwd"] {
            let outcome = h
                .router
                .dispatch(
                    &DispatchRequest::new("a1", "view_file", json!({ "path": path }), "/repo", 1),
                    grant_all(),
                    CancelToken::new(),
                )
                .await;
            assert!(outcome.is_denied(), "{} ? {:?}", path, outcome);
            assert!(
                outcome.reason().contains("outside the project sandbox"),
                "{} ? {:?}",
                path,
                outcome
            );
        }
    }

    #[tokio::test]
    async fn scoped_tool_denied_when_the_agent_works_elsewhere() {
        let h = RouterHarness::new();
        let mut d = read_descriptor("view_auth");
        d.scope = Some("src/auth".to_string());
        h.router.registry().register(d).unwrap();
        // Scope, not policy, is what this test is about.
        h.allow("view_auth");
        let req =
            DispatchRequest::new("a1", "view_auth", json!({ "path": "token.rs" }), "/repo", 1)
                .with_working_dir("/repo/docs");
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        assert!(outcome.is_denied(), "{:?}", outcome);
        assert!(outcome.reason().contains("scoped to"), "{:?}", outcome);

        // From inside the scope it works.
        let req =
            DispatchRequest::new("a1", "view_auth", json!({ "path": "token.rs" }), "/repo", 1)
                .with_working_dir("/repo/src/auth");
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        assert!(outcome.is_completed(), "{:?}", outcome);
    }

    #[tokio::test]
    async fn claim_conflict_between_two_agents_is_denied() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        // agent-1 takes the claim.
        h.claims
            .acquire(
                Claim::new(
                    "agent-1",
                    normalize_resource("/repo/src/a.rs"),
                    ClaimMode::Exclusive,
                    0,
                ),
                0,
            )
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new(
                    "agent-2",
                    "write_to_file",
                    json!({ "path": "src/a.rs", "content": "x" }),
                    "/repo",
                    100,
                ),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(outcome.is_denied(), "{:?}", outcome);
        assert!(
            outcome.reason().contains("resource conflict"),
            "{:?}",
            outcome
        );
        assert!(outcome.reason().contains("agent-1"), "{:?}", outcome);
        assert_eq!(h.call_count(), 0);
    }

    #[tokio::test]
    async fn prefix_claim_conflicts_end_to_end() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        h.claims
            .acquire(
                Claim::new(
                    "agent-1",
                    normalize_resource("/repo/src/auth"),
                    ClaimMode::Exclusive,
                    0,
                ),
                0,
            )
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new(
                    "agent-2",
                    "write_to_file",
                    json!({ "path": "src/auth/token.rs", "content": "x" }),
                    "/repo",
                    100,
                ),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(outcome.is_denied(), "{:?}", outcome);
        assert!(
            outcome.reason().contains("resource conflict"),
            "{:?}",
            outcome
        );
    }

    #[tokio::test]
    async fn claim_is_released_after_a_successful_write() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        h.allow("write_to_file");
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new(
                    "a1",
                    "write_to_file",
                    json!({ "path": "src/a.rs", "content": "x" }),
                    "/repo",
                    1,
                ),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(outcome.is_completed(), "{:?}", outcome);
        assert_eq!(h.claims.count(1), 0, "the claim must not leak");
        // A second agent can write the same path immediately.
        assert!(h
            .router
            .may_proceed("a2", "src/a.rs", "/repo", ClaimMode::Exclusive, 1)
            .is_ok());
    }

    #[tokio::test]
    async fn claim_is_released_after_an_executor_failure() {
        let h = RouterHarness::with_mock(Arc::new(MockExecutor::failing("disk on fire")));
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        // Policy is not what this test is about; get past the approval gate.
        h.allow("write_to_file");
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new(
                    "a1",
                    "write_to_file",
                    json!({ "path": "src/a.rs", "content": "x" }),
                    "/repo",
                    1,
                ),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(
            outcome.is_denied() || matches!(outcome, DispatchOutcome::Failed { .. }),
            "{:?}",
            outcome
        );
        assert_eq!(h.claims.count(1), 0, "the claim must not leak on failure");
    }

    #[tokio::test]
    async fn policy_confirm_becomes_needs_approval_then_runs_once_approved() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        // Force a Confirm on a read tool through a saved deny-free rule set is
        // not possible, so use an unknown-effect tool: `write_to_file` is a
        // mutation, but it takes a claim; use `git_commit` instead (Confirm,
        // no claim).
        let mut commit = read_descriptor("git_commit");
        commit.effect = super::super::descriptor::ToolEffect::Execute;
        h.router.registry().register(commit).unwrap();

        let req = DispatchRequest::new(
            "a1",
            "git_commit",
            json!({ "path": "README.md" }),
            "/repo",
            100,
        )
        .with_session("s1");
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        let approval_id = match &outcome {
            DispatchOutcome::NeedsApproval {
                approval_id,
                reason,
                ..
            } => {
                assert!(!reason.is_empty());
                approval_id.clone()
            }
            other => panic!("expected NeedsApproval, got {:?}", other),
        };
        assert!(outcome.wants_tool_calls(), "the turn is suspended");
        assert!(!outcome.is_terminal());
        assert!(outcome.result().is_none());
        assert_eq!(h.call_count(), 0, "nothing runs before approval");
        assert_eq!(h.approvals.pending_count(), 1);

        // The user approves.
        h.approvals
            .resolve(&approval_id, Some("s1"), true, 200)
            .unwrap();
        let outcome = h
            .router
            .dispatch_approved(&req, grant_all(), CancelToken::new(), &approval_id)
            .await;
        assert!(outcome.is_completed(), "{:?}", outcome);
        assert_eq!(h.call_count(), 1);
    }

    #[tokio::test]
    async fn approval_timeout_denies() {
        let registry = ApprovalRegistry::new(40, 4);
        let request = registry
            .request(
                "a1",
                None,
                "write_to_file",
                "src/a.rs",
                RiskLevel::Confirm,
                "file modification",
                &json!({ "path": "src/a.rs" }),
                None,
                chrono_now_ms(),
            )
            .unwrap();
        let start = Instant::now();
        let err = registry.await_decision(&request.id).await.unwrap_err();
        assert!(matches!(err, ApprovalError::Expired(_)), "{:?}", err);
        assert!(
            start.elapsed() >= Duration::from_millis(30),
            "must actually have waited"
        );
        // And a second wait denies immediately rather than hanging.
        assert!(registry.await_decision(&request.id).await.is_err());
    }

    #[tokio::test]
    async fn unknown_approval_id_is_an_error() {
        let registry = ApprovalRegistry::new(50, 4);
        assert!(matches!(
            registry.resolve("no-such-approval", None, true, 0),
            Err(ApprovalError::Unknown(_))
        ));
        assert!(matches!(
            registry.await_decision("no-such-approval").await,
            Err(ApprovalError::Unknown(_))
        ));
        assert!(!registry.is_approved("no-such-approval", "a1", "view_file", &json!({}), 0));
        assert!(registry.get("no-such-approval").is_none());
    }

    #[tokio::test]
    async fn an_approval_covers_one_call_from_one_agent() {
        let registry = ApprovalRegistry::new(10_000, 4);
        let args = json!({ "path": "src/a.rs", "content": "x" });
        let id = registry
            .request(
                "a1",
                Some("s1"),
                "write_to_file",
                "src/a.rs",
                RiskLevel::Confirm,
                "r",
                &args,
                None,
                0,
            )
            .unwrap()
            .id;
        registry.resolve(&id, Some("s1"), true, 0).unwrap();

        // The retry the approval was raised for.
        assert!(registry.is_approved(&id, "a1", "write_to_file", &args, 0));
        // Different arguments are a different call: the user never saw this one.
        assert!(!registry.is_approved(
            &id,
            "a1",
            "write_to_file",
            &json!({ "path": "src/b.rs", "content": "x" }),
            0
        ));
        // Different tool, same agent.
        assert!(!registry.is_approved(&id, "a1", "apply_patch", &args, 0));
        // Another agent cannot borrow the consent.
        assert!(!registry.is_approved(&id, "a2", "write_to_file", &args, 0));
        // Past the deadline.
        assert!(!registry.is_approved(&id, "a1", "write_to_file", &args, 10_000));

        // A denial never becomes an approval.
        let denied = registry
            .request(
                "a1",
                Some("s1"),
                "write_to_file",
                "src/a.rs",
                RiskLevel::Confirm,
                "r",
                &args,
                None,
                0,
            )
            .unwrap()
            .id;
        registry.resolve(&denied, Some("s1"), false, 0).unwrap();
        assert!(!registry.is_approved(&denied, "a1", "write_to_file", &args, 0));
    }

    #[tokio::test]
    async fn a_resolved_approval_cannot_be_resolved_twice() {
        let registry = ApprovalRegistry::new(1_000, 4);
        let id = registry
            .request(
                "a1",
                None,
                "write_to_file",
                "a",
                RiskLevel::Confirm,
                "r",
                &json!({}),
                None,
                chrono_now_ms(),
            )
            .unwrap()
            .id;
        assert!(registry.resolve(&id, None, true, chrono_now_ms()).is_ok());
        assert!(matches!(
            registry.resolve(&id, None, true, chrono_now_ms()),
            Err(ApprovalError::Unknown(_))
        ));
    }

    #[tokio::test]
    async fn approval_from_another_session_is_refused() {
        let registry = ApprovalRegistry::new(1_000, 4);
        let id = registry
            .request(
                "a1",
                Some("s1"),
                "write_to_file",
                "a",
                RiskLevel::Confirm,
                "r",
                &json!({}),
                None,
                chrono_now_ms(),
            )
            .unwrap()
            .id;
        assert!(registry
            .resolve(&id, Some("s2"), true, chrono_now_ms())
            .is_err());
        // Still pending, so the rightful session can answer.
        assert_eq!(registry.pending_count(), 1);
        assert!(registry
            .resolve(&id, Some("s1"), true, chrono_now_ms())
            .is_ok());
    }

    #[tokio::test]
    async fn pending_approvals_are_capped_and_past_the_cap_denies() {
        let registry = ApprovalRegistry::new(1_000, 2);
        let now = chrono_now_ms();
        for i in 0..2 {
            registry
                .request(
                    "a1",
                    None,
                    "write_to_file",
                    &format!("a{}", i),
                    RiskLevel::Confirm,
                    "r",
                    &json!({}),
                    None,
                    now,
                )
                .unwrap();
        }
        let err = registry
            .request(
                "a1",
                None,
                "write_to_file",
                "a2",
                RiskLevel::Confirm,
                "r",
                &json!({}),
                None,
                now,
            )
            .unwrap_err();
        assert!(
            matches!(err, ApprovalError::Saturated { limit: 2, .. }),
            "{:?}",
            err
        );
        assert_eq!(registry.pending_count(), 2);
    }

    #[tokio::test]
    async fn expired_approvals_free_the_cap() {
        let registry = ApprovalRegistry::new(30, 2);
        let now = chrono_now_ms();
        for i in 0..2 {
            registry
                .request(
                    "a1",
                    None,
                    "write_to_file",
                    &format!("a{}", i),
                    RiskLevel::Confirm,
                    "r",
                    &json!({}),
                    None,
                    now,
                )
                .unwrap();
        }
        // Past the deadline the next request sweeps and succeeds.
        tokio::time::sleep(Duration::from_millis(60)).await;
        registry
            .request(
                "a1",
                None,
                "write_to_file",
                "a2",
                RiskLevel::Confirm,
                "r",
                &json!({}),
                None,
                chrono_now_ms(),
            )
            .unwrap();
        assert_eq!(registry.pending_count(), 1);
    }

    #[tokio::test]
    async fn cancel_agent_denies_pending_approvals() {
        let registry = ApprovalRegistry::new(1_000, 8);
        let now = chrono_now_ms();
        let id = registry
            .request(
                "a1",
                None,
                "write_to_file",
                "a",
                RiskLevel::Confirm,
                "r",
                &json!({}),
                None,
                now,
            )
            .unwrap()
            .id;
        registry
            .request(
                "a2",
                None,
                "write_to_file",
                "b",
                RiskLevel::Confirm,
                "r",
                &json!({}),
                None,
                now,
            )
            .unwrap();
        assert_eq!(registry.cancel_agent("a1"), 1);
        assert_eq!(registry.pending_count(), 1);
        assert!(matches!(
            registry.await_decision(&id).await,
            Err(ApprovalError::Unknown(_))
        ));
    }

    #[tokio::test]
    async fn executor_error_is_failed() {
        let h = RouterHarness::with_mock(Arc::new(MockExecutor::failing("ENOENT")));
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        match &outcome {
            DispatchOutcome::Failed { error } => {
                assert!(error.contains("view_file"), "{}", error);
                assert!(error.contains("ENOENT"), "{}", error);
            }
            other => panic!("expected Failed, got {:?}", other),
        }
        assert!(outcome.is_terminal());
        assert!(!outcome.wants_tool_calls());
    }

    #[tokio::test]
    async fn timeout_is_failed_and_releases_the_claim() {
        let h = RouterHarness::with_mock(Arc::new(MockExecutor::ok(json!("late")).slow(2_000)));
        let mut d = read_descriptor("slow_tool");
        d.timeout_ms = 40;
        h.router.registry().register(d).unwrap();
        h.allow("slow_tool");
        let start = Instant::now();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "slow_tool", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(
            matches!(outcome, DispatchOutcome::Failed { .. }),
            "{:?}",
            outcome
        );
        assert!(outcome.reason().contains("timed out"), "{:?}", outcome);
        assert!(
            start.elapsed() < Duration::from_millis(1_000),
            "did not wait for the tool"
        );
    }

    #[tokio::test]
    async fn timeout_of_a_write_releases_the_claim() {
        let h = RouterHarness::with_mock(Arc::new(MockExecutor::ok(json!("late")).slow(2_000)));
        let mut d = write_descriptor("slow_write");
        d.timeout_ms = 40;
        h.router.registry().register(d).unwrap();
        h.allow("slow_write");
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new(
                    "a1",
                    "slow_write",
                    json!({ "path": "src/a.rs", "content": "x" }),
                    "/repo",
                    1,
                ),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(
            matches!(outcome, DispatchOutcome::Failed { .. }),
            "{:?}",
            outcome
        );
        assert_eq!(h.claims.count(1), 0);
    }

    #[tokio::test]
    async fn cancellation_mid_execution_is_failed() {
        let h = RouterHarness::with_executor(Arc::new(
            MockExecutor::ok(json!("done"))
                .slow(5_000)
                .honour_cancellation(),
        ));
        let mut d = read_descriptor("slow_tool");
        d.timeout_ms = 10_000;
        h.router.registry().register(d).unwrap();
        h.allow("slow_tool");
        let cancel = CancelToken::new();
        let signal = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            signal.cancel();
        });
        let start = Instant::now();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "slow_tool", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                cancel,
            )
            .await;
        assert!(
            matches!(outcome, DispatchOutcome::Failed { .. }),
            "{:?}",
            outcome
        );
        assert!(outcome.reason().contains("cancelled"), "{:?}", outcome);
        assert!(start.elapsed() < Duration::from_millis(2_000));
    }

    #[tokio::test]
    async fn cancellation_before_execution_never_calls_the_tool() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(cancel.is_cancelled());
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                cancel.clone(),
            )
            .await;
        assert!(
            matches!(outcome, DispatchOutcome::Failed { .. }),
            "{:?}",
            outcome
        );
        assert!(
            outcome.reason().contains("cancelled before"),
            "{:?}",
            outcome
        );
        assert_eq!(h.call_count(), 0);
    }

    #[tokio::test]
    async fn long_results_are_truncated() {
        let mut h = RouterHarness::with_mock(Arc::new(MockExecutor::ok(json!("x".repeat(5_000)))));
        h.set_normalizer(ResultNormalizer::new(100));
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        match outcome {
            DispatchOutcome::Completed { result, .. } => {
                assert_eq!(result["truncated"], json!(true));
                assert_eq!(result["ok"], json!(true));
                assert_eq!(result["original_chars"], json!(5_000));
                let output = result["output"].as_str().expect("string output");
                assert!(
                    output.len() <= 140,
                    "output should be bounded: {}",
                    output.len()
                );
                assert!(output.contains("chars truncated"), "{}", output);
            }
            other => panic!("expected completion, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn structured_results_keep_their_shape_when_small() {
        let h = RouterHarness::with_mock(Arc::new(MockExecutor::ok(json!({ "lines": [1, 2, 3] }))));
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        let result = outcome.result().expect("result");
        assert_eq!(result["output"], json!({ "lines": [1, 2, 3] }));
        assert_eq!(result["truncated"], json!(false));
    }

    #[tokio::test]
    async fn idempotency_key_replays_instead_of_re_executing() {
        let h = RouterHarness::new();
        h.router
            .registry()
            .register(write_descriptor("write_to_file"))
            .unwrap();
        h.allow("write_to_file");
        let req = DispatchRequest::new(
            "a1",
            "write_to_file",
            json!({ "path": "src/a.rs", "content": "x" }),
            "/repo",
            1,
        )
        .with_idempotency_key("turn-7-tool-1");
        let first = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        assert!(first.is_completed(), "{:?}", first);
        let second = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        assert_eq!(first, second);
        assert_eq!(h.call_count(), 1, "must not write twice");

        // A different call under the same key is not a replay.
        let other = DispatchRequest::new(
            "a1",
            "write_to_file",
            json!({ "path": "src/b.rs", "content": "x" }),
            "/repo",
            2,
        )
        .with_idempotency_key("turn-7-tool-1");
        assert!(h
            .router
            .dispatch(&other, grant_all(), CancelToken::new())
            .await
            .is_completed());
        assert_eq!(h.call_count(), 2);

        // Another agent has its own keyspace.
        let other_agent = DispatchRequest::new(
            "a2",
            "write_to_file",
            json!({ "path": "src/a.rs", "content": "x" }),
            "/repo",
            3,
        )
        .with_idempotency_key("turn-7-tool-1");
        assert!(h
            .router
            .dispatch(&other_agent, grant_all(), CancelToken::new())
            .await
            .is_completed());
        assert_eq!(h.call_count(), 3);
    }

    #[tokio::test]
    async fn a_deny_is_never_recorded_as_an_idempotent_completion() {
        let h = RouterHarness::new();
        let req = DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1)
            .with_idempotency_key("k");
        assert!(h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await
            .is_denied());
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        // The denial was not cached, so registering the tool makes it work.
        let outcome = h
            .router
            .dispatch(&req, grant_all(), CancelToken::new())
            .await;
        assert!(outcome.is_completed(), "{:?}", outcome);
    }

    #[tokio::test]
    async fn unconfigured_executor_fails_closed() {
        let h = RouterHarness::with_executor(Arc::new(UnconfiguredExecutor));
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(
            matches!(outcome, DispatchOutcome::Failed { .. }),
            "{:?}",
            outcome
        );
        assert!(
            outcome.reason().contains("no ToolExecutor"),
            "{:?}",
            outcome
        );
    }

    #[tokio::test]
    async fn stages_are_individually_callable() {
        let h = RouterHarness::new();
        let d = write_descriptor("write_to_file");
        h.router.registry().register(d.clone()).unwrap();
        let req = DispatchRequest::new(
            "a1",
            "write_to_file",
            json!({ "path": "src/a.rs", "content": "x" }),
            "/repo",
            10,
        );
        let ctx = req.context(grant_all());

        let resolved = h.router.resolve_stage("write_to_file").unwrap();
        assert_eq!(resolved.name, "write_to_file");
        assert!(h.router.validate_stage(&resolved, &req.arguments).is_ok());
        assert!(h.router.capability_stage(&resolved, &ctx).is_ok());
        assert!(h
            .router
            .scope_stage(&resolved, &req.arguments, &ctx)
            .is_ok());
        let guard = h
            .router
            .claim_stage(&resolved, &req.arguments, &ctx)
            .unwrap()
            .expect("a write takes a claim");
        assert_eq!(guard.resources().len(), 1);
        drop(guard);
        // The policy stage is where an approval appears.
        match h
            .router
            .policy_stage(&resolved, &req.arguments, &ctx, false)
        {
            PolicyDecision::Confirm { reason, .. } => assert!(reason.contains("confirm")),
            other => panic!("{:?}", other),
        }
        // …and the execute stage on its own.
        let (value, _ms) = h
            .router
            .execute_stage(&resolved, &req.arguments, &ctx, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(value, json!({ "content": "hello" }));
        assert_eq!(h.router.normalize_stage(value)["ok"], json!(true));
    }

    #[tokio::test]
    async fn release_agent_drops_claims_and_approvals() {
        let h = RouterHarness::new();
        h.claims
            .acquire(
                Claim::new(
                    "a1",
                    normalize_resource("/repo/src/a.rs"),
                    ClaimMode::Exclusive,
                    0,
                ),
                0,
            )
            .unwrap();
        h.approvals
            .request(
                "a1",
                None,
                "write_to_file",
                "a",
                RiskLevel::Confirm,
                "r",
                &json!({}),
                None,
                chrono_now_ms(),
            )
            .unwrap();
        assert_eq!(h.router.release_agent("a1"), (1, 1));
        assert_eq!(h.claims.count(0), 0);
        assert_eq!(h.approvals.pending_count(), 0);
    }

    #[tokio::test]
    async fn suggestions_are_ranked() {
        let h = RouterHarness::new();
        for name in ["view_file", "view_file_range", "list_dir"] {
            h.registry.register(read_descriptor(name)).unwrap();
        }
        // A truncation: the registered name contains the needle.
        assert_eq!(
            h.router.suggest("view_fil", 1),
            vec!["view_file".to_string()]
        );
        // A transposition: the two differ by one adjacent swap and by nothing
        // else, which no prefix or substring test can see.
        assert_eq!(
            h.router.suggest("viwe_file", 1),
            vec!["view_file".to_string()]
        );
        // Two swaps is a different word.
        assert!(h.router.suggest("vwei_flir", 3).is_empty());
        assert!(h.router.suggest("zzzzzz", 3).is_empty());
        assert_eq!(h.router.suggest("list_dir", 3).len(), 1);
    }

    #[tokio::test]
    async fn the_mock_executor_records_what_it_was_asked_to_run() {
        let h = RouterHarness::new();
        h.registry.register(read_descriptor("view_file")).unwrap();
        let args = json!({ "path": "src/a.rs" });
        h.router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", args.clone(), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await
            .is_completed();
        assert_eq!(h.executor().last_args(), Some(args));
    }

    #[test]
    fn normalizer_envelope_and_error_shape() {
        let n = ResultNormalizer::new(10);
        let out = n.normalize(json!("short"));
        assert_eq!(out["ok"], json!(true));
        assert_eq!(out["output"], json!("short"));
        assert_eq!(out["truncated"], json!(false));
        let out = n.normalize(json!({ "a": "0123456789abcdef" }));
        assert_eq!(out["truncated"], json!(true));
        let out = n.normalize_error("view_file", &RouterError::Timeout { timeout_ms: 5 });
        assert_eq!(out["ok"], json!(false));
        assert!(out["output"].as_str().unwrap().contains("timed out"));
    }

    #[test]
    fn bound_middle_keeps_both_ends() {
        let text: String = (0..100)
            .map(|i| char::from(b'a' + (i % 26) as u8))
            .collect();
        let bounded = bound_middle(&text, 20);
        assert!(bounded.starts_with('a'));
        assert!(bounded.contains("chars truncated"));
        assert_eq!(bound_middle("short", 20), "short");
        assert_eq!(bound_middle("abcdefgh", 4).chars().count(), 5);
    }

    #[test]
    fn outcome_helpers() {
        assert!(DispatchOutcome::denied("no").is_denied());
        assert!(DispatchOutcome::failed("no").reason().contains("no"));
        assert!(!DispatchOutcome::denied("no").wants_tool_calls());
        assert!(DispatchOutcome::NeedsApproval {
            approval_id: "a".into(),
            reason: "r".into(),
            preview: None
        }
        .wants_tool_calls());
    }

    #[test]
    fn approval_payload_matches_the_frontend_shape() {
        let request = ApprovalRequest {
            id: "apr-1".into(),
            agent_id: "a1".into(),
            session_id: Some("s1".into()),
            tool: "run_command".into(),
            resource: "npm install".into(),
            arguments_preview: json!({ "command": "npm install" }),
            preview: None,
            sentence: "Haru wants to run a shell command".into(),
            created_ms: 1,
            expires_ms: 2,
        };
        let payload = request.to_payload(RiskLevel::Elevated);
        assert_eq!(payload["type"], json!("tool_approval_pending"));
        assert_eq!(payload["risk"], json!("elevated"));
        assert_eq!(payload["approval_id"], json!("apr-1"));
        assert!(request.is_expired(2));
        assert!(!request.is_expired(1));
    }

    #[test]
    fn bounded_arguments_are_capped() {
        let huge = json!({ "content": "x".repeat(APPROVAL_ARG_PREVIEW_CHARS * 2) });
        let bounded = bounded_arguments(&huge);
        assert!(bounded.is_string());
        assert!(bounded.as_str().unwrap().len() < huge.to_string().len());
        let small = json!({ "command": "ls" });
        assert_eq!(bounded_arguments(&small), small);
    }

    #[tokio::test]
    async fn legacy_executor_adapter_bridges_a_string_returning_tool() {
        let executor = testing::LegacyExecutor::new(
            |_tool: &str,
             _args: &Value,
             _root: &str|
             -> BoxFuture<'static, Result<Value, String>> {
                Box::pin(async { Ok(json!("legacy ok")) })
            },
        );
        let h = RouterHarness::with_executor(Arc::new(executor));
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert_eq!(
            outcome.result().expect("result")["output"],
            json!("legacy ok")
        );

        // …and its errors become a Failed outcome.
        let executor = testing::LegacyExecutor::new(
            |_tool: &str,
             _args: &Value,
             _root: &str|
             -> BoxFuture<'static, Result<Value, String>> {
                Box::pin(async { Err("no such file".to_string()) })
            },
        );
        let h = RouterHarness::with_executor(Arc::new(executor));
        h.router
            .registry()
            .register(read_descriptor("view_file"))
            .unwrap();
        let outcome = h
            .router
            .dispatch(
                &DispatchRequest::new("a1", "view_file", json!({ "path": "a" }), "/repo", 1),
                grant_all(),
                CancelToken::new(),
            )
            .await;
        assert!(
            matches!(outcome, DispatchOutcome::Failed { .. }),
            "{:?}",
            outcome
        );
        assert!(outcome.reason().contains("no such file"));
    }

    #[test]
    fn sequence_is_monotonic() {
        let a = next_sequence();
        let b = next_sequence();
        assert!(b > a);
    }
}

/// Shared fixtures for the router tests, kept in a private module so the
/// production API surface stays exactly what `mod.rs` re-exports.
#[cfg(test)]
mod crate_test_support {
    use super::super::claims::InMemoryClaimStore;
    use super::super::descriptor::{
        Capability, RiskLevel, ToolDescriptor, ToolEffect, ToolProvider,
    };
    use super::super::policy::{GateAuthority, PolicyEngine, Rule, RuleEffect, StaticPolicySource};
    use super::super::registry::{AgentGrant, ToolRegistry};
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    pub struct RouterHarness {
        pub router: Arc<Router>,
        /// Present when the harness was built with a [`testing::MockExecutor`];
        /// the call-count assertions use it.
        pub executor: Option<Arc<testing::MockExecutor>>,
        pub claims: Arc<InMemoryClaimStore>,
        pub approvals: Arc<ApprovalRegistry>,
        /// The registry the router shares; a handle so a test can register a
        /// descriptor without going through `router.registry()`.
        pub registry: Arc<ToolRegistry>,
        pub rules: Arc<StaticPolicySource>,
    }

    impl RouterHarness {
        pub fn new() -> Self {
            RouterHarness::build(Arc::new(testing::MockExecutor::default()))
        }

        pub fn with_mock(executor: Arc<testing::MockExecutor>) -> Self {
            RouterHarness::build(executor)
        }

        pub fn with_executor(executor: Arc<dyn ToolExecutor>) -> Self {
            RouterHarness::build_dyn(executor)
        }

        fn build(executor: Arc<testing::MockExecutor>) -> Self {
            let mut h = RouterHarness::build_dyn(executor.clone());
            h.executor = Some(executor);
            h
        }

        /// Build a router whose policy defers to an external gate, the way the
        /// harness is wired: `agent::permissions::enforce_tool_gate` decides
        /// whether the user is prompted, and the router only adds denials.
        ///
        /// `approve` is what the gate answers for each call.
        pub fn with_legacy_gate(executor: Arc<testing::MockExecutor>, approve: bool) -> Self {
            let registry = Arc::new(ToolRegistry::new());
            let rules = Arc::new(StaticPolicySource::default());
            let policy = Arc::new(
                PolicyEngine::new(rules.clone())
                    .with_legacy_gate(Arc::new(testing::StubGate::new(approve)))
                    .with_authority(GateAuthority::Legacy),
            );
            let router = Router::new(
                registry.clone(),
                policy,
                InMemoryClaimStore::shared(),
                Arc::new(ApprovalRegistry::default()),
                executor.clone(),
            );
            RouterHarness {
                router: Arc::new(router),
                executor: Some(executor),
                claims: InMemoryClaimStore::shared(),
                approvals: Arc::new(ApprovalRegistry::default()),
                registry,
                rules,
            }
        }

        fn build_dyn(executor: Arc<dyn ToolExecutor>) -> Self {
            let registry = Arc::new(ToolRegistry::new());
            let rules = Arc::new(StaticPolicySource::default());
            let policy = Arc::new(PolicyEngine::new(rules.clone()));
            let claims = InMemoryClaimStore::shared();
            let approvals = Arc::new(ApprovalRegistry::default());
            let router = Router::new(
                registry.clone(),
                policy,
                claims.clone(),
                approvals.clone(),
                executor,
            );
            RouterHarness {
                router: Arc::new(router),
                executor: None,
                claims,
                approvals,
                registry,
                rules,
            }
        }

        /// Seed an "always allow" rule so a test can reach the execute stage
        /// without an approval round trip.
        pub fn allow(&self, tool_glob: &str) {
            self.rules.add(Rule::new(
                format!("allow-{}", tool_glob),
                RuleEffect::Allow,
                tool_glob,
                "*",
                1,
            ));
        }

        pub fn executor(&self) -> &Arc<testing::MockExecutor> {
            self.executor
                .as_ref()
                .expect("this harness was built with a MockExecutor")
        }

        pub fn call_count(&self) -> usize {
            self.executor().call_count()
        }

        pub fn set_normalizer(&mut self, normalizer: ResultNormalizer) {
            if let Some(router) = Arc::get_mut(&mut self.router) {
                router.set_normalizer(normalizer);
            }
        }
    }

    pub fn grant_all() -> AgentGrant {
        AgentGrant::new("a1")
            .with_capabilities(Capability::ALL)
            .with_sandbox_root("/repo")
            .with_working_dir("/repo")
    }

    pub fn read_descriptor(name: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            name,
            "Read the file at {path}",
            json!({
                "type": "object",
                "required": ["path"],
                "properties": { "path": { "type": "string" } }
            }),
            ToolProvider::Native {
                module: "agent_tools".into(),
            },
            ToolEffect::Read,
        )
        .with_capability(Capability::ReadFiles)
        .with_risk(RiskLevel::Safe)
    }

    pub fn write_descriptor(name: &str) -> ToolDescriptor {
        ToolDescriptor::with_effect_defaults(
            name,
            "Write content to {path}",
            json!({
                "type": "object",
                "required": ["path", "content"],
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                }
            }),
            ToolProvider::Native {
                module: "swarm".into(),
            },
            ToolEffect::Write,
        )
        .with_capability(Capability::ModifyFiles)
    }
}
