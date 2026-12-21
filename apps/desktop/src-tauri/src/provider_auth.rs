//! Provider account-linking contract and a pure flow state machine.
//!
//! This module owns the vocabulary a provider account UI needs — methods,
//! interactions, responses, phases, state and errors — and the transition rules
//! that keep a sign-in flow addressable, owner-scoped and cancellable. It is
//! deliberately free of I/O: no HTTP, no database, no Tauri. A provider driver
//! supplies interactions (an authorization URL, a device code, terminal output)
//! and persists the credential itself; this machine only tracks the flow.
//!
//! Security invariants enforced here:
//!
//! - A flow belongs to one provider instance and one owner session. Starting or
//!   answering with any other owner is rejected.
//! - A flow id is single-use. A new `start` replaces the previous flow, so an
//!   older callback or response can only ever see [`ProviderAuthError::UnknownFlow`].
//! - Credential values are validated but never stored in the state machine and
//!   never rendered by `Debug`; errors carry static text only, so a token, code
//!   or URL can never leak through an error string.
//! - `complete` is limited to OAuth browser flows and only accepts loopback
//!   HTTP(S) callbacks or an explicitly allowlisted HTTPS host.
//! - Terminal phases are immutable: a duplicate response, callback or cancel
//!   returns the same terminal state without processing anything.
//!
//! The flow lifecycle is:
//!
//! ```text
//! Idle ──start──▶ Starting ──present──▶ Waiting ──respond/complete──▶ Verifying
//!                    │                     │                              │
//!                    └──────────cancel─────┴──────────────cancel──────────┴──▶ Cancelled
//!                                          │
//!                                          ├──succeed──▶ Succeeded
//!                                          └──fail─────▶ Failed
//! ```
//!
//! API-key methods skip `Starting`: their field descriptors are already known,
//! so `start` presents the credentials interaction immediately and returns
//! `Waiting`.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use url::{Host, Url};
use uuid::Uuid;

const MAX_TOKEN_LEN: usize = 128;
const MAX_FIELD_NAME_LEN: usize = 64;
const MAX_FIELD_LABEL_LEN: usize = 120;
const MAX_USER_CODE_LEN: usize = 256;
const MAX_TERMINAL_OUTPUT_LEN: usize = 64 * 1024;
const MAX_CREDENTIAL_VALUE_LEN: usize = 8 * 1024;
const MAX_URL_LEN: usize = 8 * 1024;
const MAX_ACCOUNT_LEN: usize = 320;

/// Where a provider sign-in currently is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthPhase {
    Idle,
    Starting,
    Waiting,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

impl ProviderAuthPhase {
    /// A terminal phase can no longer be advanced by `respond` or `complete`.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }

    /// A flow that has started but has not reached a terminal phase.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Waiting | Self::Verifying)
    }
}

/// The mechanism a sign-in method uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthMethodKind {
    /// The user pastes one or more credentials (e.g. an API key).
    ApiKey,
    /// Browser OAuth with an authorization URL and optional callback.
    #[serde(rename = "oauth")]
    OAuth,
    /// RFC 8628-style device code.
    Device,
    /// The provider's own CLI owns the login; HARU only reports status.
    External,
}

/// One input in a credentials form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthField {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub secret: bool,
}

/// A sign-in method a provider exposes. Shared by every provider kind so the UI
/// renders a method list instead of provider-specific dialogs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAuthMethod {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub kind: ProviderAuthMethodKind,
    #[serde(default)]
    pub fields: Vec<AuthField>,
    #[serde(default)]
    pub can_remove: bool,
    #[serde(default)]
    pub account_email: Option<String>,
    /// Official page a browser-assisted API-key method points the user to.
    /// Never a callback URL, credential URL or provider response value.
    #[serde(default)]
    pub help_url: Option<String>,
}

/// The step the client may need to show. Every variant carries a stable `id` so
/// a response can be matched to the step it answers.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderAuthInteraction {
    Browser {
        id: String,
        url: String,
        #[serde(default)]
        accepts_callback: bool,
    },
    DeviceCode {
        id: String,
        url: String,
        user_code: String,
    },
    Credentials {
        id: String,
        fields: Vec<AuthField>,
    },
    Terminal {
        id: String,
        output: String,
    },
}

impl ProviderAuthInteraction {
    /// The interaction id a [`ProviderAuthResponse`] must echo back.
    pub fn id(&self) -> &str {
        match self {
            Self::Browser { id, .. }
            | Self::DeviceCode { id, .. }
            | Self::Credentials { id, .. }
            | Self::Terminal { id, .. } => id,
        }
    }
}

impl fmt::Debug for ProviderAuthInteraction {
    // Device codes, terminal output and browser URLs can carry one-time
    // secrets. Never let a panic hook or log line print them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Browser {
                id,
                accepts_callback,
                ..
            } => f
                .debug_struct("Browser")
                .field("id", id)
                .field("accepts_callback", accepts_callback)
                .finish_non_exhaustive(),
            Self::DeviceCode { id, .. } => f
                .debug_struct("DeviceCode")
                .field("id", id)
                .finish_non_exhaustive(),
            Self::Credentials { id, fields } => f
                .debug_struct("Credentials")
                .field("id", id)
                .field("field_count", &fields.len())
                .finish_non_exhaustive(),
            Self::Terminal { id, output } => f
                .debug_struct("Terminal")
                .field("id", id)
                .field("output_chars", &output.chars().count())
                .finish_non_exhaustive(),
        }
    }
}

/// A client answer to an interaction.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderAuthResponse {
    /// `accept: false` is the explicit decline action.
    Browser {
        accept: bool,
    },
    Credentials {
        values: BTreeMap<String, String>,
    },
    Terminal {
        data: String,
    },
}

impl fmt::Debug for ProviderAuthResponse {
    // Credential values are secrets; print only their shape.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Browser { accept } => f.debug_struct("Browser").field("accept", accept).finish(),
            Self::Credentials { values } => f
                .debug_struct("Credentials")
                .field("value_count", &values.len())
                .finish_non_exhaustive(),
            Self::Terminal { data } => f
                .debug_struct("Terminal")
                .field("data_chars", &data.chars().count())
                .finish_non_exhaustive(),
        }
    }
}

/// The serializable snapshot a client renders. `account` is a display label
/// (email / org), never a token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAuthState {
    pub instance_id: String,
    pub phase: ProviderAuthPhase,
    pub flow_id: Option<String>,
    pub authorization_url: Option<String>,
    pub message: Option<String>,
    pub methods: Vec<ProviderAuthMethod>,
    pub interaction: Option<ProviderAuthInteraction>,
    pub account: Option<String>,
}

/// A failed transition. Display text is static: variants deliberately carry no
/// user, provider or URL data, so tokens, OAuth codes and callback URLs cannot
/// appear in an error string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthError {
    NotStarted,
    UnknownFlow,
    WrongOwner,
    InvalidOwner,
    FlowInProgress,
    WrongPhase,
    UnsupportedMethod,
    InvalidMethod,
    InvalidFlowId,
    InvalidInteraction,
    InteractionMismatch,
    InvalidResponse,
    MissingField,
    UnexpectedField,
    InvalidAuthorizationUrl,
    InvalidCallbackUrl,
    CallbackNotAllowed,
    CallbackNotAccepted,
}

impl ProviderAuthError {
    /// The safe, user-facing sentence. Kept in one place so every caller (IPC,
    /// log, frontend) renders the same text.
    pub fn user_message(self) -> &'static str {
        match self {
            Self::NotStarted => "No provider sign-in is in progress.",
            Self::UnknownFlow => "That sign-in flow is no longer active.",
            Self::WrongOwner => "This sign-in flow belongs to another session.",
            Self::InvalidOwner => "The session that started sign-in is not valid.",
            Self::FlowInProgress => "A sign-in flow is already in progress.",
            Self::WrongPhase => "Sign-in is not waiting for that action.",
            Self::UnsupportedMethod => "This sign-in method is not available here.",
            Self::InvalidMethod => "That sign-in method is not usable.",
            Self::InvalidFlowId => "The sign-in flow could not be started.",
            Self::InvalidInteraction => "The provider sent an invalid sign-in step.",
            Self::InteractionMismatch => "The sign-in step does not match the active flow.",
            Self::InvalidResponse => "That response is not valid for the current sign-in step.",
            Self::MissingField => "A required sign-in field is missing.",
            Self::UnexpectedField => "The response contains an unexpected sign-in field.",
            Self::InvalidAuthorizationUrl => "The provider's sign-in address is not usable.",
            Self::InvalidCallbackUrl => "The sign-in callback address is not usable.",
            Self::CallbackNotAllowed => "The sign-in callback address is not allowed.",
            Self::CallbackNotAccepted => "This sign-in flow does not accept a callback.",
        }
    }
}

impl fmt::Display for ProviderAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.user_message())
    }
}

impl std::error::Error for ProviderAuthError {}

/// A provider-side failure, mapped to a message that is safe to display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthFailure {
    Timeout,
    Rejected,
    Network,
    Internal,
    UnsupportedToken,
    TokenRejected,
    MissingPermission,
    NoAccess,
    Unavailable,
    NoSeat,
    QuotaExceeded,
}

impl ProviderAuthFailure {
    pub fn user_message(self) -> &'static str {
        match self {
            Self::Timeout => "Sign-in timed out.",
            Self::Rejected => "The provider declined the sign-in.",
            Self::Network => "The provider could not be reached.",
            Self::Internal => "Sign-in could not be completed.",
            Self::UnsupportedToken => {
                "Classic tokens are not supported by the Copilot API - create a fine-grained token with Copilot Requests."
            }
            Self::TokenRejected => {
                "GitHub rejected the token. It may be expired, revoked or not have Copilot access."
            }
            Self::MissingPermission => {
                "The token is missing the Copilot Requests permission. Edit the fine-grained token and add it under Account permissions."
            }
            Self::NoAccess => {
                "This GitHub account or organization has no Copilot access for this token."
            }
            Self::Unavailable => "Copilot is not available for this account.",
            Self::NoSeat => "This account has no active Copilot seat.",
            Self::QuotaExceeded => {
                "Copilot plan limit reached - wait for the limit to reset or upgrade your Copilot plan: https://docs.github.com/en/copilot/about-github-copilot/plans-for-github-copilot"
            }
        }
    }
}

/// Source of unguessable, single-use flow ids. Implement this in tests (or for
/// deterministic fixtures) or use [`UuidFlowIds`].
pub trait FlowIdSource: Send + Sync {
    fn next_flow_id(&self) -> String;
}

/// UUID v4 flow ids. `uuid` is already a HARU dependency; this adds no new one.
#[derive(Debug, Default)]
pub struct UuidFlowIds;

impl UuidFlowIds {
    pub fn new() -> Self {
        Self
    }
}

impl FlowIdSource for UuidFlowIds {
    fn next_flow_id(&self) -> String {
        Uuid::new_v4().to_string()
    }
}

/// Deterministic `prefix-N` flow ids for tests and fixtures.
#[derive(Debug)]
pub struct SequentialFlowIds {
    prefix: String,
    next: AtomicU64,
}

impl SequentialFlowIds {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            next: AtomicU64::new(0),
        }
    }
}

impl Default for SequentialFlowIds {
    fn default() -> Self {
        Self::new("flow")
    }
}

impl FlowIdSource for SequentialFlowIds {
    fn next_flow_id(&self) -> String {
        let n = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        format!("{}-{}", self.prefix, n)
    }
}

struct ActiveFlow {
    flow_id: String,
    owner_session: String,
    method_id: String,
    method_kind: ProviderAuthMethodKind,
    interaction: Option<ProviderAuthInteraction>,
}

impl ActiveFlow {
    fn authorization_url(&self) -> Option<String> {
        match &self.interaction {
            Some(ProviderAuthInteraction::Browser { url, .. })
            | Some(ProviderAuthInteraction::DeviceCode { url, .. }) => Some(url.clone()),
            _ => None,
        }
    }
}

/// A single provider instance's sign-in machine.
///
/// One flow is active at a time per instance. The machine is pure and
/// synchronous; a driver calls [`present_interaction`](Self::present_interaction)
/// when the provider produces the browser URL / device code and persists the
/// credential after `respond` or `complete`.
pub struct ProviderAuthFlow {
    instance_id: String,
    owner_session: String,
    methods: Vec<ProviderAuthMethod>,
    phase: ProviderAuthPhase,
    flow: Option<ActiveFlow>,
    /// Static strings only: a state message can never be built from provider or
    /// user input.
    message: Option<&'static str>,
    account: Option<String>,
    allowed_callback_hosts: Vec<String>,
    id_source: Arc<dyn FlowIdSource>,
}

impl ProviderAuthFlow {
    pub fn new(instance_id: impl Into<String>, owner_session: impl Into<String>) -> Self {
        Self::with_id_source(instance_id, owner_session, Arc::new(UuidFlowIds))
    }

    /// Deterministic constructor for tests: flow ids are `flow-1`, `flow-2`, …
    pub fn deterministic(instance_id: impl Into<String>, owner_session: impl Into<String>) -> Self {
        Self::with_id_source(
            instance_id,
            owner_session,
            Arc::new(SequentialFlowIds::new("flow")),
        )
    }

    pub fn with_id_source(
        instance_id: impl Into<String>,
        owner_session: impl Into<String>,
        id_source: Arc<dyn FlowIdSource>,
    ) -> Self {
        Self {
            instance_id: instance_id.into(),
            owner_session: owner_session.into(),
            methods: Vec::new(),
            phase: ProviderAuthPhase::Idle,
            flow: None,
            message: None,
            account: None,
            allowed_callback_hosts: Vec::new(),
            id_source,
        }
    }

    /// Replace the advertised method catalog. Descriptors are provider data;
    /// `start` still validates the descriptor it is given.
    pub fn set_methods(&mut self, methods: Vec<ProviderAuthMethod>) {
        self.methods = methods;
    }

    pub fn methods(&self) -> &[ProviderAuthMethod] {
        &self.methods
    }

    /// Allow non-loopback HTTPS callbacks for exactly this host (case
    /// insensitive, no scheme or path). Loopback HTTP/S is always accepted.
    pub fn allow_callback_host(&mut self, host: impl AsRef<str>) {
        let host = host.as_ref().trim().to_ascii_lowercase();
        if host.is_empty() || host.contains(['/', ':', '@']) {
            return;
        }
        if !self.allowed_callback_hosts.iter().any(|h| h == &host) {
            self.allowed_callback_hosts.push(host);
        }
    }

    pub fn allowed_callback_hosts(&self) -> &[String] {
        &self.allowed_callback_hosts
    }

    pub fn phase(&self) -> ProviderAuthPhase {
        self.phase
    }

    pub fn is_terminal(&self) -> bool {
        self.phase.is_terminal()
    }

    pub fn active_flow_id(&self) -> Option<&str> {
        self.flow.as_ref().map(|flow| flow.flow_id.as_str())
    }

    pub fn active_method_id(&self) -> Option<&str> {
        self.flow.as_ref().map(|flow| flow.method_id.as_str())
    }

    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    /// Snapshot for the UI and IPC. Contains no credential values.
    pub fn state(&self) -> ProviderAuthState {
        ProviderAuthState {
            instance_id: self.instance_id.clone(),
            phase: self.phase,
            flow_id: self.flow.as_ref().map(|flow| flow.flow_id.clone()),
            authorization_url: self.flow.as_ref().and_then(ActiveFlow::authorization_url),
            message: self.message.map(str::to_string),
            methods: self.methods.clone(),
            interaction: self.flow.as_ref().and_then(|flow| flow.interaction.clone()),
            account: self.account.clone(),
        }
    }

    /// Begin a sign-in. The owner session must match the one this machine was
    /// built for. Only one flow may be active at a time.
    ///
    /// `ApiKey` methods are immediately put in `Waiting` with a credentials
    /// interaction built from `method.fields`; other kinds return `Starting`
    /// and expect the driver to call `present_interaction`.
    pub fn start(
        &mut self,
        method: &ProviderAuthMethod,
        owner_session: &str,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        self.ensure_owner(owner_session)?;
        validate_method(method)?;
        if method.kind == ProviderAuthMethodKind::External {
            // External methods are reported by the provider CLI only; there is
            // no in-app interaction this machine could drive.
            return Err(ProviderAuthError::UnsupportedMethod);
        }
        if self.phase.is_active() {
            return Err(ProviderAuthError::FlowInProgress);
        }

        let flow_id = self.id_source.next_flow_id();
        if !is_safe_token(&flow_id) {
            return Err(ProviderAuthError::InvalidFlowId);
        }

        if let Some(existing) = self.methods.iter().find(|m| m.id == method.id) {
            if existing.kind != method.kind {
                return Err(ProviderAuthError::InvalidMethod);
            }
        }
        match self.methods.iter_mut().find(|m| m.id == method.id) {
            Some(existing) => *existing = method.clone(),
            None => self.methods.push(method.clone()),
        }

        let interaction = if method.kind == ProviderAuthMethodKind::ApiKey {
            Some(ProviderAuthInteraction::Credentials {
                id: format!("{flow_id}:credentials"),
                fields: method.fields.clone(),
            })
        } else {
            None
        };

        self.phase = if interaction.is_some() {
            ProviderAuthPhase::Waiting
        } else {
            ProviderAuthPhase::Starting
        };
        self.message = Some(if self.phase == ProviderAuthPhase::Waiting {
            "Enter the credentials for this provider."
        } else {
            "Starting provider sign-in."
        });
        self.flow = Some(ActiveFlow {
            flow_id,
            owner_session: self.owner_session.clone(),
            method_id: method.id.clone(),
            method_kind: method.kind,
            interaction,
        });
        if self.account.is_none() {
            self.account = sanitize_account(method.account_email.as_deref());
        }
        Ok(self.state())
    }

    /// Attach the provider-produced step (authorization URL, device code,
    /// terminal output). Only valid while the flow is `Starting`, and the
    /// interaction kind must fit the method kind.
    pub fn present_interaction(
        &mut self,
        flow_id: &str,
        interaction: ProviderAuthInteraction,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        let (current_flow_id, method_kind) = match self.flow.as_ref() {
            Some(flow) => (flow.flow_id.as_str(), flow.method_kind),
            None => return Err(ProviderAuthError::NotStarted),
        };
        if current_flow_id != flow_id {
            return Err(ProviderAuthError::UnknownFlow);
        }
        if self.phase != ProviderAuthPhase::Starting {
            return Err(ProviderAuthError::WrongPhase);
        }
        if !interaction_fits(method_kind, &interaction) {
            return Err(ProviderAuthError::InteractionMismatch);
        }
        let interaction = sanitize_interaction(interaction)?;
        if let Some(flow) = self.flow.as_mut() {
            flow.interaction = Some(interaction);
        }
        self.phase = ProviderAuthPhase::Waiting;
        self.message = Some("Waiting for provider sign-in to finish.");
        Ok(self.state())
    }

    /// Answer the active interaction as the machine's owner.
    pub fn respond(
        &mut self,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        let owner = self.owner_session.clone();
        self.respond_for(&owner, flow_id, interaction_id, response)
    }

    /// Owner-explicit form of [`respond`](Self::respond). A response from a
    /// session other than the flow owner is rejected without changing state.
    pub fn respond_for(
        &mut self,
        owner_session: &str,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        self.ensure_active_flow(owner_session, flow_id)?;
        if self.phase.is_terminal() {
            return Ok(self.state());
        }
        if self.phase != ProviderAuthPhase::Waiting {
            return Err(ProviderAuthError::WrongPhase);
        }

        enum Decision {
            Verify,
            Cancel,
        }

        let decision = {
            let interaction = self
                .flow
                .as_ref()
                .and_then(|flow| flow.interaction.as_ref())
                .ok_or(ProviderAuthError::WrongPhase)?;
            if interaction.id() != interaction_id {
                return Err(ProviderAuthError::InteractionMismatch);
            }
            match (interaction, &response) {
                (
                    ProviderAuthInteraction::Browser { .. },
                    ProviderAuthResponse::Browser { accept: true },
                ) => Decision::Verify,
                (
                    ProviderAuthInteraction::Browser { .. },
                    ProviderAuthResponse::Browser { accept: false },
                ) => Decision::Cancel,
                (
                    ProviderAuthInteraction::Credentials { fields, .. },
                    ProviderAuthResponse::Credentials { values },
                ) => {
                    validate_credentials(fields, values)?;
                    Decision::Verify
                }
                (
                    ProviderAuthInteraction::Terminal { .. },
                    ProviderAuthResponse::Terminal { data },
                ) => {
                    if data.chars().count() > MAX_TERMINAL_OUTPUT_LEN {
                        return Err(ProviderAuthError::InvalidResponse);
                    }
                    Decision::Verify
                }
                _ => return Err(ProviderAuthError::InvalidResponse),
            }
        };

        match decision {
            Decision::Verify => {
                self.phase = ProviderAuthPhase::Verifying;
                self.message = Some("Verifying provider sign-in.");
            }
            Decision::Cancel => {
                self.phase = ProviderAuthPhase::Cancelled;
                self.message = Some("Sign-in was cancelled.");
                self.clear_interaction();
            }
        }
        Ok(self.state())
    }

    /// Complete an OAuth browser flow from the callback URL. The URL is parsed
    /// and discarded; it is never stored or echoed by an error.
    pub fn complete(
        &mut self,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        let owner = self.owner_session.clone();
        self.complete_for(&owner, flow_id, callback_url)
    }

    /// Owner-explicit form of [`complete`](Self::complete).
    pub fn complete_for(
        &mut self,
        owner_session: &str,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        self.ensure_active_flow(owner_session, flow_id)?;
        if self.phase.is_terminal() {
            return Ok(self.state());
        }

        let method_kind = self
            .flow
            .as_ref()
            .map(|flow| flow.method_kind)
            .ok_or(ProviderAuthError::NotStarted)?;
        if method_kind != ProviderAuthMethodKind::OAuth {
            return Err(ProviderAuthError::UnsupportedMethod);
        }
        if !matches!(
            self.phase,
            ProviderAuthPhase::Waiting | ProviderAuthPhase::Verifying
        ) {
            return Err(ProviderAuthError::WrongPhase);
        }

        let accepts_callback = match self
            .flow
            .as_ref()
            .and_then(|flow| flow.interaction.as_ref())
        {
            Some(ProviderAuthInteraction::Browser {
                accepts_callback, ..
            }) => *accepts_callback,
            _ => return Err(ProviderAuthError::UnsupportedMethod),
        };
        if !accepts_callback {
            return Err(ProviderAuthError::CallbackNotAccepted);
        }

        self.validate_callback_url(callback_url)?;
        self.phase = ProviderAuthPhase::Succeeded;
        self.message = Some("Provider account connected.");
        self.clear_interaction();
        Ok(self.state())
    }

    /// Mark the provider-side verification as successful and attach the display
    /// account (email / org) when known.
    pub fn succeed(
        &mut self,
        flow_id: &str,
        account: Option<String>,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        let owner = self.owner_session.clone();
        self.succeed_for(&owner, flow_id, account)
    }

    pub fn succeed_for(
        &mut self,
        owner_session: &str,
        flow_id: &str,
        account: Option<String>,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        self.ensure_active_flow(owner_session, flow_id)?;
        if self.phase.is_terminal() {
            return Ok(self.state());
        }
        if !matches!(
            self.phase,
            ProviderAuthPhase::Waiting | ProviderAuthPhase::Verifying
        ) {
            return Err(ProviderAuthError::WrongPhase);
        }
        self.phase = ProviderAuthPhase::Succeeded;
        self.message = Some("Provider account connected.");
        // The credential is authoritative for the identity: never keep showing
        // an old account label when the provider does not report the new one.
        self.account = sanitize_account(account.as_deref());
        self.clear_interaction();
        Ok(self.state())
    }

    /// Mark the flow failed with a message chosen from a static set.
    pub fn fail(
        &mut self,
        flow_id: &str,
        reason: ProviderAuthFailure,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        let owner = self.owner_session.clone();
        self.fail_for(&owner, flow_id, reason)
    }

    pub fn fail_for(
        &mut self,
        owner_session: &str,
        flow_id: &str,
        reason: ProviderAuthFailure,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        self.ensure_active_flow(owner_session, flow_id)?;
        if self.phase.is_terminal() {
            return Ok(self.state());
        }
        self.phase = ProviderAuthPhase::Failed;
        self.message = Some(reason.user_message());
        self.clear_interaction();
        Ok(self.state())
    }

    /// Cancel the active flow. Cancelling an already terminal flow is a no-op
    /// that returns the terminal state unchanged.
    pub fn cancel(&mut self, flow_id: &str) -> Result<ProviderAuthState, ProviderAuthError> {
        let owner = self.owner_session.clone();
        self.cancel_for(&owner, flow_id)
    }

    pub fn cancel_for(
        &mut self,
        owner_session: &str,
        flow_id: &str,
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        self.ensure_active_flow(owner_session, flow_id)?;
        if self.phase.is_terminal() {
            return Ok(self.state());
        }
        self.phase = ProviderAuthPhase::Cancelled;
        self.message = Some("Sign-in was cancelled.");
        self.clear_interaction();
        Ok(self.state())
    }

    /// Sign out: discard any active flow and the account label. Methods remain.
    pub fn logout(&mut self) -> ProviderAuthState {
        self.phase = ProviderAuthPhase::Idle;
        self.flow = None;
        self.message = None;
        self.account = None;
        self.state()
    }

    fn ensure_owner(&self, owner_session: &str) -> Result<(), ProviderAuthError> {
        if owner_session.trim().is_empty() {
            return Err(ProviderAuthError::InvalidOwner);
        }
        if owner_session != self.owner_session {
            return Err(ProviderAuthError::WrongOwner);
        }
        Ok(())
    }

    fn ensure_active_flow(
        &self,
        owner_session: &str,
        flow_id: &str,
    ) -> Result<(), ProviderAuthError> {
        let flow = self.flow.as_ref().ok_or(ProviderAuthError::NotStarted)?;
        if flow.flow_id != flow_id {
            return Err(ProviderAuthError::UnknownFlow);
        }
        self.ensure_owner(owner_session)?;
        if flow.owner_session != owner_session {
            return Err(ProviderAuthError::WrongOwner);
        }
        Ok(())
    }

    fn clear_interaction(&mut self) {
        if let Some(flow) = self.flow.as_mut() {
            flow.interaction = None;
        }
    }

    fn validate_callback_url(&self, raw: &str) -> Result<(), ProviderAuthError> {
        let url = parse_http_url(raw).ok_or(ProviderAuthError::InvalidCallbackUrl)?;
        if is_loopback_host(&url) {
            return Ok(());
        }
        if url.scheme() == "https" && self.callback_host_allowed(&url) {
            return Ok(());
        }
        Err(ProviderAuthError::CallbackNotAllowed)
    }

    fn callback_host_allowed(&self, url: &Url) -> bool {
        match url.host() {
            Some(Host::Domain(domain)) => self
                .allowed_callback_hosts
                .iter()
                .any(|host| host.eq_ignore_ascii_case(domain)),
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

fn is_safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_LEN
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn fields_valid(fields: &[AuthField]) -> bool {
    let mut seen = HashSet::new();
    fields.iter().all(|field| {
        is_safe_token(&field.name)
            && field.name.len() <= MAX_FIELD_NAME_LEN
            && !field.label.trim().is_empty()
            && field.label.chars().count() <= MAX_FIELD_LABEL_LEN
            && !field.label.chars().any(char::is_control)
            && seen.insert(field.name.as_str())
    })
}

fn validate_method(method: &ProviderAuthMethod) -> Result<(), ProviderAuthError> {
    if !is_safe_token(&method.id) || method.name.trim().is_empty() {
        return Err(ProviderAuthError::InvalidMethod);
    }
    if method.kind == ProviderAuthMethodKind::ApiKey {
        if method.fields.is_empty() {
            return Err(ProviderAuthError::InvalidMethod);
        }
    } else if !method.fields.is_empty() {
        // Only credentials methods render fields; a browser/device/external
        // descriptor with fields is a provider bug, not a UI choice.
        return Err(ProviderAuthError::InvalidMethod);
    }
    if !fields_valid(&method.fields) {
        return Err(ProviderAuthError::InvalidMethod);
    }
    if method
        .account_email
        .as_deref()
        .is_some_and(|email| sanitize_account(Some(email)).is_none())
    {
        return Err(ProviderAuthError::InvalidMethod);
    }
    if method
        .help_url
        .as_deref()
        .is_some_and(|url| validate_authorization_url(url).is_err())
    {
        return Err(ProviderAuthError::InvalidMethod);
    }
    Ok(())
}

fn interaction_fits(kind: ProviderAuthMethodKind, interaction: &ProviderAuthInteraction) -> bool {
    match kind {
        ProviderAuthMethodKind::ApiKey => {
            matches!(interaction, ProviderAuthInteraction::Credentials { .. })
        }
        ProviderAuthMethodKind::OAuth => {
            matches!(interaction, ProviderAuthInteraction::Browser { .. })
        }
        ProviderAuthMethodKind::Device => matches!(
            interaction,
            ProviderAuthInteraction::DeviceCode { .. } | ProviderAuthInteraction::Terminal { .. }
        ),
        ProviderAuthMethodKind::External => false,
    }
}

fn sanitize_interaction(
    interaction: ProviderAuthInteraction,
) -> Result<ProviderAuthInteraction, ProviderAuthError> {
    match interaction {
        ProviderAuthInteraction::Browser {
            id,
            url,
            accepts_callback,
        } => {
            if !is_safe_token(&id) {
                return Err(ProviderAuthError::InvalidInteraction);
            }
            validate_authorization_url(&url)?;
            Ok(ProviderAuthInteraction::Browser {
                id,
                url,
                accepts_callback,
            })
        }
        ProviderAuthInteraction::DeviceCode { id, url, user_code } => {
            if !is_safe_token(&id) {
                return Err(ProviderAuthError::InvalidInteraction);
            }
            validate_authorization_url(&url)?;
            let user_code = user_code.trim().to_string();
            if user_code.is_empty()
                || user_code.chars().count() > MAX_USER_CODE_LEN
                || user_code.chars().any(char::is_control)
            {
                return Err(ProviderAuthError::InvalidInteraction);
            }
            Ok(ProviderAuthInteraction::DeviceCode { id, url, user_code })
        }
        ProviderAuthInteraction::Credentials { id, fields } => {
            if !is_safe_token(&id) || !fields_valid(&fields) {
                return Err(ProviderAuthError::InvalidInteraction);
            }
            Ok(ProviderAuthInteraction::Credentials { id, fields })
        }
        ProviderAuthInteraction::Terminal { id, output } => {
            if !is_safe_token(&id) {
                return Err(ProviderAuthError::InvalidInteraction);
            }
            let output = truncate_text(&strip_ansi(&output), MAX_TERMINAL_OUTPUT_LEN);
            Ok(ProviderAuthInteraction::Terminal { id, output })
        }
    }
}

fn validate_credentials(
    fields: &[AuthField],
    values: &BTreeMap<String, String>,
) -> Result<(), ProviderAuthError> {
    for name in values.keys() {
        if !fields.iter().any(|field| field.name == *name) {
            return Err(ProviderAuthError::UnexpectedField);
        }
    }
    for field in fields {
        let Some(value) = values.get(&field.name) else {
            return Err(ProviderAuthError::MissingField);
        };
        // A secret may legitimately contain internal whitespace (PEM keys), but
        // a blank value is never a real credential.
        if value.trim().is_empty() {
            return Err(ProviderAuthError::MissingField);
        }
        if value.len() > MAX_CREDENTIAL_VALUE_LEN || value.contains('\0') {
            return Err(ProviderAuthError::InvalidResponse);
        }
    }
    Ok(())
}

fn validate_authorization_url(raw: &str) -> Result<(), ProviderAuthError> {
    let url = parse_http_url(raw).ok_or(ProviderAuthError::InvalidAuthorizationUrl)?;
    if url.scheme() == "http" && !is_loopback_host(&url) {
        return Err(ProviderAuthError::InvalidAuthorizationUrl);
    }
    Ok(())
}

fn parse_http_url(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_LEN {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    // Userinfo in a callback/sign-in URL is never legitimate and can smuggle
    // one origin past a host check.
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.host()?;
    Some(url)
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

fn sanitize_account(account: Option<&str>) -> Option<String> {
    let account = account?.trim();
    if account.is_empty() {
        return None;
    }
    let cleaned: String = account
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_ACCOUNT_LEN)
        .collect();
    if cleaned.trim().is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        text.chars().take(max_chars).collect()
    }
}

/// Remove ANSI CSI/OSC sequences so terminal output is rendered as plain text.
fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                // CSI: parameters/intermediates end at a byte in 0x40..=0x7E.
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                // OSC: terminated by BEL or ST (ESC \).
                let mut saw_escape = false;
                for next in chars.by_ref() {
                    if next == '\u{7}' {
                        break;
                    }
                    if saw_escape && next == '\\' {
                        break;
                    }
                    saw_escape = next == '\u{1b}';
                }
            }
            Some(_) => {
                // Two-character escape (e.g. ESC c).
                chars.next();
            }
            None => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const OWNER: &str = "owner-session";
    const INTRUDER: &str = "other-session";

    fn oauth_method() -> ProviderAuthMethod {
        ProviderAuthMethod {
            id: "browser".to_string(),
            name: "Sign in with browser".to_string(),
            description: "Open the provider sign-in page.".to_string(),
            kind: ProviderAuthMethodKind::OAuth,
            fields: Vec::new(),
            can_remove: true,
            account_email: None,
            help_url: None,
        }
    }

    fn api_key_method() -> ProviderAuthMethod {
        ProviderAuthMethod {
            id: "api-key".to_string(),
            name: "API key".to_string(),
            description: "Paste an API key.".to_string(),
            kind: ProviderAuthMethodKind::ApiKey,
            fields: vec![
                AuthField {
                    name: "api_key".to_string(),
                    label: "API key".to_string(),
                    secret: true,
                },
                AuthField {
                    name: "org".to_string(),
                    label: "Organization".to_string(),
                    secret: false,
                },
            ],
            can_remove: false,
            account_email: None,
            help_url: None,
        }
    }

    fn device_method() -> ProviderAuthMethod {
        ProviderAuthMethod {
            id: "device".to_string(),
            name: "Device code".to_string(),
            description: "Enter a code on the provider site.".to_string(),
            kind: ProviderAuthMethodKind::Device,
            fields: Vec::new(),
            can_remove: true,
            account_email: None,
            help_url: None,
        }
    }

    fn external_method() -> ProviderAuthMethod {
        ProviderAuthMethod {
            id: "cli".to_string(),
            name: "Provider CLI".to_string(),
            description: "Sign in with the provider CLI.".to_string(),
            kind: ProviderAuthMethodKind::External,
            fields: Vec::new(),
            can_remove: false,
            account_email: None,
            help_url: None,
        }
    }

    fn new_flow() -> ProviderAuthFlow {
        ProviderAuthFlow::deterministic("provider-instance", OWNER)
    }

    fn start_browser_flow(flow: &mut ProviderAuthFlow) -> (String, String) {
        let state = flow.start(&oauth_method(), OWNER).expect("start");
        let flow_id = state.flow_id.expect("flow id");
        let interaction_id = format!("{flow_id}-browser");
        let state = flow
            .present_interaction(
                &flow_id,
                ProviderAuthInteraction::Browser {
                    id: interaction_id.clone(),
                    url: "https://provider.example/authorize?client_id=haru".to_string(),
                    accepts_callback: true,
                },
            )
            .expect("present browser interaction");
        assert_eq!(state.phase, ProviderAuthPhase::Waiting);
        (flow_id, interaction_id)
    }

    fn complete_url(
        url: &str,
        allowed_hosts: &[&str],
    ) -> Result<ProviderAuthState, ProviderAuthError> {
        let mut flow = new_flow();
        for host in allowed_hosts {
            flow.allow_callback_host(host);
        }
        let (flow_id, _) = start_browser_flow(&mut flow);
        flow.complete(&flow_id, url)
    }

    fn credential_values() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("api_key".to_string(), "sk-test-value".to_string()),
            ("org".to_string(), "acme".to_string()),
        ])
    }

    #[test]
    fn new_flow_is_idle_and_lists_methods() {
        let mut flow = new_flow();
        flow.set_methods(vec![oauth_method(), api_key_method()]);
        let state = flow.state();
        assert_eq!(state.instance_id, "provider-instance");
        assert_eq!(state.phase, ProviderAuthPhase::Idle);
        assert_eq!(state.flow_id, None);
        assert_eq!(state.authorization_url, None);
        assert_eq!(state.interaction, None);
        assert_eq!(state.account, None);
        assert_eq!(state.methods.len(), 2);
    }

    #[test]
    fn start_rejects_wrong_owner_and_external_methods() {
        let mut flow = new_flow();
        assert_eq!(
            flow.start(&oauth_method(), INTRUDER).unwrap_err(),
            ProviderAuthError::WrongOwner
        );
        assert_eq!(
            flow.start(&oauth_method(), "").unwrap_err(),
            ProviderAuthError::InvalidOwner
        );
        assert_eq!(
            flow.start(&external_method(), OWNER).unwrap_err(),
            ProviderAuthError::UnsupportedMethod
        );
        assert_eq!(flow.phase(), ProviderAuthPhase::Idle);
    }

    #[test]
    fn start_validates_the_method_descriptor() {
        let mut flow = new_flow();

        let mut no_fields = api_key_method();
        no_fields.fields.clear();
        assert_eq!(
            flow.start(&no_fields, OWNER).unwrap_err(),
            ProviderAuthError::InvalidMethod
        );

        let mut oauth_with_fields = oauth_method();
        oauth_with_fields.fields = vec![AuthField {
            name: "token".to_string(),
            label: "Token".to_string(),
            secret: true,
        }];
        assert_eq!(
            flow.start(&oauth_with_fields, OWNER).unwrap_err(),
            ProviderAuthError::InvalidMethod
        );

        let mut bad_field = api_key_method();
        bad_field.fields[0].name = "bad field".to_string();
        assert_eq!(
            flow.start(&bad_field, OWNER).unwrap_err(),
            ProviderAuthError::InvalidMethod
        );
        assert_eq!(flow.phase(), ProviderAuthPhase::Idle);
    }

    #[test]
    fn start_twice_is_rejected_while_active() {
        let mut flow = new_flow();
        let (flow_id, _) = start_browser_flow(&mut flow);
        assert_eq!(
            flow.start(&oauth_method(), OWNER).unwrap_err(),
            ProviderAuthError::FlowInProgress
        );
        assert_eq!(flow.active_flow_id(), Some(flow_id.as_str()));
        assert_eq!(flow.phase(), ProviderAuthPhase::Waiting);
    }

    #[test]
    fn respond_before_start_is_rejected() {
        let mut flow = new_flow();
        assert_eq!(
            flow.respond(
                "flow-1",
                "interaction",
                ProviderAuthResponse::Browser { accept: true }
            )
            .unwrap_err(),
            ProviderAuthError::NotStarted
        );
        assert_eq!(
            flow.complete("flow-1", "http://127.0.0.1/callback")
                .unwrap_err(),
            ProviderAuthError::NotStarted
        );
        assert_eq!(
            flow.cancel("flow-1").unwrap_err(),
            ProviderAuthError::NotStarted
        );
        assert_eq!(flow.phase(), ProviderAuthPhase::Idle);
    }

    #[test]
    fn stale_flow_id_is_rejected() {
        let mut flow = new_flow();
        let (stale_flow, stale_interaction) = start_browser_flow(&mut flow);
        flow.cancel(&stale_flow).unwrap();

        let (current_flow, current_interaction) = start_browser_flow(&mut flow);
        assert_ne!(stale_flow, current_flow);
        assert_ne!(stale_interaction, current_interaction);

        assert_eq!(
            flow.respond(
                &stale_flow,
                &stale_interaction,
                ProviderAuthResponse::Browser { accept: true }
            )
            .unwrap_err(),
            ProviderAuthError::UnknownFlow
        );
        assert_eq!(
            flow.complete(&stale_flow, "http://127.0.0.1/callback")
                .unwrap_err(),
            ProviderAuthError::UnknownFlow
        );
        assert_eq!(
            flow.cancel(&stale_flow).unwrap_err(),
            ProviderAuthError::UnknownFlow
        );
        assert_eq!(flow.active_flow_id(), Some(current_flow.as_str()));
        assert_eq!(flow.phase(), ProviderAuthPhase::Waiting);
    }

    #[test]
    fn wrong_owner_cannot_respond_or_complete() {
        let mut flow = new_flow();
        let (flow_id, interaction_id) = start_browser_flow(&mut flow);
        assert_eq!(
            flow.respond_for(
                INTRUDER,
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Browser { accept: true }
            )
            .unwrap_err(),
            ProviderAuthError::WrongOwner
        );
        assert_eq!(
            flow.complete_for(INTRUDER, &flow_id, "http://127.0.0.1/callback")
                .unwrap_err(),
            ProviderAuthError::WrongOwner
        );
        assert_eq!(
            flow.cancel_for(INTRUDER, &flow_id).unwrap_err(),
            ProviderAuthError::WrongOwner
        );
        assert_eq!(flow.phase(), ProviderAuthPhase::Waiting);
    }

    #[test]
    fn browser_accept_moves_to_verifying() {
        let mut flow = new_flow();
        let (flow_id, interaction_id) = start_browser_flow(&mut flow);
        let state = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Browser { accept: true },
            )
            .unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Verifying);
        assert!(state.interaction.is_some());
        assert_eq!(
            state.authorization_url.as_deref(),
            Some("https://provider.example/authorize?client_id=haru")
        );
    }

    #[test]
    fn browser_decline_cancels_and_is_idempotent() {
        let mut flow = new_flow();
        let (flow_id, interaction_id) = start_browser_flow(&mut flow);
        let state = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Browser { accept: false },
            )
            .unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Cancelled);
        assert_eq!(state.interaction, None);
        assert_eq!(state.authorization_url, None);
        assert_eq!(state.flow_id.as_deref(), Some(flow_id.as_str()));

        let again = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Browser { accept: true },
            )
            .unwrap();
        assert_eq!(again.phase, ProviderAuthPhase::Cancelled);
    }

    #[test]
    fn respond_rejects_wrong_interaction_id_and_wrong_phase() {
        let mut flow = new_flow();
        let state = flow.start(&oauth_method(), OWNER).unwrap();
        let flow_id = state.flow_id.clone().unwrap();
        // No interaction presented yet.
        assert_eq!(
            flow.respond(
                &flow_id,
                "missing",
                ProviderAuthResponse::Browser { accept: true }
            )
            .unwrap_err(),
            ProviderAuthError::WrongPhase
        );

        let presentation = flow
            .present_interaction(
                &flow_id,
                ProviderAuthInteraction::Browser {
                    id: "browser-1".to_string(),
                    url: "https://provider.example/authorize".to_string(),
                    accepts_callback: true,
                },
            )
            .unwrap();
        assert_eq!(presentation.phase, ProviderAuthPhase::Waiting);
        assert_eq!(
            flow.respond(
                &flow_id,
                "not-the-interaction",
                ProviderAuthResponse::Browser { accept: true }
            )
            .unwrap_err(),
            ProviderAuthError::InteractionMismatch
        );
    }

    #[test]
    fn present_interaction_must_fit_the_method() {
        let mut flow = new_flow();
        let state = flow.start(&oauth_method(), OWNER).unwrap();
        let flow_id = state.flow_id.unwrap();
        assert_eq!(
            flow.present_interaction(
                &flow_id,
                ProviderAuthInteraction::Credentials {
                    id: "creds".to_string(),
                    fields: vec![AuthField {
                        name: "api_key".to_string(),
                        label: "API key".to_string(),
                        secret: true,
                    }],
                },
            )
            .unwrap_err(),
            ProviderAuthError::InteractionMismatch
        );
        assert_eq!(flow.phase(), ProviderAuthPhase::Starting);
    }

    #[test]
    fn credentials_require_every_regular_field() {
        let mut flow = new_flow();
        let state = flow.start(&api_key_method(), OWNER).unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Waiting);
        let flow_id = state.flow_id.clone().unwrap();
        let interaction_id = state.interaction.as_ref().unwrap().id().to_string();

        let missing = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Credentials {
                    values: BTreeMap::from([("api_key".to_string(), "sk-test".to_string())]),
                },
            )
            .unwrap_err();
        assert_eq!(missing, ProviderAuthError::MissingField);

        let blank = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Credentials {
                    values: BTreeMap::from([
                        ("api_key".to_string(), "sk-test".to_string()),
                        ("org".to_string(), "   ".to_string()),
                    ]),
                },
            )
            .unwrap_err();
        assert_eq!(blank, ProviderAuthError::MissingField);
        assert_eq!(flow.phase(), ProviderAuthPhase::Waiting);
    }

    #[test]
    fn credentials_require_a_non_blank_secret() {
        let mut flow = new_flow();
        let state = flow.start(&api_key_method(), OWNER).unwrap();
        let flow_id = state.flow_id.clone().unwrap();
        let interaction_id = state.interaction.as_ref().unwrap().id().to_string();

        let err = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Credentials {
                    values: BTreeMap::from([
                        ("api_key".to_string(), "   ".to_string()),
                        ("org".to_string(), "acme".to_string()),
                    ]),
                },
            )
            .unwrap_err();
        assert_eq!(err, ProviderAuthError::MissingField);
        assert_eq!(flow.phase(), ProviderAuthPhase::Waiting);
    }

    #[test]
    fn credentials_reject_unknown_fields_without_echoing_values() {
        let mut flow = new_flow();
        let state = flow.start(&api_key_method(), OWNER).unwrap();
        let flow_id = state.flow_id.clone().unwrap();
        let interaction_id = state.interaction.as_ref().unwrap().id().to_string();

        let err = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Credentials {
                    values: BTreeMap::from([
                        ("api_key".to_string(), "sk-live-SECRET".to_string()),
                        ("org".to_string(), "acme".to_string()),
                        ("token".to_string(), "OTHER-SECRET".to_string()),
                    ]),
                },
            )
            .unwrap_err();
        assert_eq!(err, ProviderAuthError::UnexpectedField);
        let text = err.to_string();
        assert!(!text.contains("sk-live-SECRET"));
        assert!(!text.contains("OTHER-SECRET"));
        assert_eq!(flow.phase(), ProviderAuthPhase::Waiting);
    }

    #[test]
    fn valid_credentials_move_to_verifying() {
        let mut flow = new_flow();
        let state = flow.start(&api_key_method(), OWNER).unwrap();
        let flow_id = state.flow_id.clone().unwrap();
        let interaction_id = state.interaction.as_ref().unwrap().id().to_string();

        let state = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Credentials {
                    values: credential_values(),
                },
            )
            .unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Verifying);
        // Values are not retained in the contract state.
        assert!(state.interaction.is_some());
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains("sk-test-value"));
    }

    #[test]
    fn complete_is_rejected_for_credentials_and_device_flows() {
        let mut flow = new_flow();
        let state = flow.start(&api_key_method(), OWNER).unwrap();
        let flow_id = state.flow_id.unwrap();
        assert_eq!(
            flow.complete(&flow_id, "http://127.0.0.1/callback")
                .unwrap_err(),
            ProviderAuthError::UnsupportedMethod
        );

        let mut flow = new_flow();
        let state = flow.start(&device_method(), OWNER).unwrap();
        let flow_id = state.flow_id.unwrap();
        let state = flow
            .present_interaction(
                &flow_id,
                ProviderAuthInteraction::DeviceCode {
                    id: "device-1".to_string(),
                    url: "https://provider.example/device".to_string(),
                    user_code: "ABCD-1234".to_string(),
                },
            )
            .unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Waiting);
        assert_eq!(
            flow.complete(&flow_id, "http://127.0.0.1/callback")
                .unwrap_err(),
            ProviderAuthError::UnsupportedMethod
        );
    }

    #[test]
    fn complete_requires_a_presented_browser_interaction() {
        let mut flow = new_flow();
        let state = flow.start(&oauth_method(), OWNER).unwrap();
        let flow_id = state.flow_id.unwrap();
        assert_eq!(
            flow.complete(&flow_id, "http://127.0.0.1/callback")
                .unwrap_err(),
            ProviderAuthError::WrongPhase
        );

        let mut flow = new_flow();
        let state = flow.start(&oauth_method(), OWNER).unwrap();
        let flow_id = state.flow_id.unwrap();
        flow.present_interaction(
            &flow_id,
            ProviderAuthInteraction::Browser {
                id: "browser-no-callback".to_string(),
                url: "https://provider.example/authorize".to_string(),
                accepts_callback: false,
            },
        )
        .unwrap();
        assert_eq!(
            flow.complete(&flow_id, "http://127.0.0.1/callback")
                .unwrap_err(),
            ProviderAuthError::CallbackNotAccepted
        );
    }

    #[test]
    fn complete_accepts_loopback_http_and_https() {
        for url in [
            "http://127.0.0.1:1455/callback",
            "http://localhost:1455/callback?code=abc",
            "http://[::1]:1455/callback",
            "https://127.0.0.1/callback",
            "https://localhost/callback",
        ] {
            let state = complete_url(url, &[]).unwrap_or_else(|err| panic!("{url}: {err}"));
            assert_eq!(state.phase, ProviderAuthPhase::Succeeded, "{url}");
            assert_eq!(state.interaction, None, "{url}");
            assert_eq!(state.authorization_url, None, "{url}");
        }
    }

    #[test]
    fn complete_accepts_only_allowlisted_https_callbacks() {
        let allowed = complete_url(
            "https://login.provider.example/oauth/callback",
            &["login.provider.example"],
        );
        assert_eq!(allowed.unwrap().phase, ProviderAuthPhase::Succeeded);

        let not_allowed = complete_url("https://evil.example/oauth/callback", &[]).unwrap_err();
        assert_eq!(not_allowed, ProviderAuthError::CallbackNotAllowed);

        let plain_http = complete_url(
            "http://login.provider.example/oauth/callback",
            &["login.provider.example"],
        )
        .unwrap_err();
        assert_eq!(plain_http, ProviderAuthError::CallbackNotAllowed);
    }

    #[test]
    fn complete_rejects_non_http_and_userinfo_urls() {
        for url in [
            "ftp://127.0.0.1/callback",
            "javascript:alert(1)",
            "https://user:pass@127.0.0.1/callback",
            "not a url?code=SECRET",
            "",
        ] {
            assert_eq!(
                complete_url(url, &["127.0.0.1"]).unwrap_err(),
                ProviderAuthError::InvalidCallbackUrl,
                "{url}"
            );
        }
    }

    #[test]
    fn callback_error_text_never_contains_the_url_or_code() {
        let err = complete_url(
            "https://evil.example/callback?code=SECRET-CODE&access_token=SECRET-TOKEN",
            &[],
        )
        .unwrap_err();
        assert_eq!(err, ProviderAuthError::CallbackNotAllowed);
        let text = err.to_string();
        assert!(!text.contains("SECRET-CODE"));
        assert!(!text.contains("SECRET-TOKEN"));
        assert!(!text.contains("evil.example"));
        assert!(!text.contains("https"));
        assert!(!text.contains("code="));
    }

    #[test]
    fn cancel_clears_the_interaction_and_is_idempotent() {
        let mut flow = new_flow();
        let (flow_id, _) = start_browser_flow(&mut flow);
        let state = flow.cancel(&flow_id).unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Cancelled);
        assert_eq!(state.interaction, None);
        assert_eq!(state.authorization_url, None);
        assert_eq!(state.message.as_deref(), Some("Sign-in was cancelled."));

        let again = flow.cancel(&flow_id).unwrap();
        assert_eq!(again.phase, ProviderAuthPhase::Cancelled);
    }

    #[test]
    fn terminal_phases_are_immutable() {
        let mut flow = new_flow();
        let (flow_id, interaction_id) = start_browser_flow(&mut flow);
        let succeeded = flow
            .complete(&flow_id, "http://127.0.0.1:1455/callback")
            .unwrap();
        assert_eq!(succeeded.phase, ProviderAuthPhase::Succeeded);

        let after_response = flow
            .respond(
                &flow_id,
                &interaction_id,
                ProviderAuthResponse::Browser { accept: false },
            )
            .unwrap();
        assert_eq!(after_response.phase, ProviderAuthPhase::Succeeded);

        let after_complete = flow
            .complete(&flow_id, "https://evil.example/callback")
            .unwrap();
        assert_eq!(after_complete.phase, ProviderAuthPhase::Succeeded);

        let after_cancel = flow.cancel(&flow_id).unwrap();
        assert_eq!(after_cancel.phase, ProviderAuthPhase::Succeeded);

        let after_fail = flow.fail(&flow_id, ProviderAuthFailure::Timeout).unwrap();
        assert_eq!(after_fail.phase, ProviderAuthPhase::Succeeded);
        assert_eq!(flow.phase(), ProviderAuthPhase::Succeeded);
    }

    #[test]
    fn fail_uses_a_static_safe_message() {
        let mut flow = new_flow();
        let (flow_id, _) = start_browser_flow(&mut flow);
        let state = flow.fail(&flow_id, ProviderAuthFailure::Rejected).unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Failed);
        assert_eq!(
            state.message.as_deref(),
            Some(ProviderAuthFailure::Rejected.user_message())
        );
        assert_eq!(state.interaction, None);
    }

    #[test]
    fn succeed_records_the_display_account_and_logout_clears_it() {
        let mut flow = new_flow();
        flow.set_methods(vec![api_key_method()]);
        let state = flow.start(&api_key_method(), OWNER).unwrap();
        let flow_id = state.flow_id.clone().unwrap();
        let interaction_id = state.interaction.as_ref().unwrap().id().to_string();
        flow.respond(
            &flow_id,
            &interaction_id,
            ProviderAuthResponse::Credentials {
                values: credential_values(),
            },
        )
        .unwrap();
        let state = flow
            .succeed(&flow_id, Some("dev@example.com".to_string()))
            .unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Succeeded);
        assert_eq!(state.account.as_deref(), Some("dev@example.com"));

        let state = flow.logout();
        assert_eq!(state.phase, ProviderAuthPhase::Idle);
        assert_eq!(state.flow_id, None);
        assert_eq!(state.interaction, None);
        assert_eq!(state.account, None);
        assert_eq!(state.methods.len(), 1);
    }

    #[test]
    fn succeed_without_an_account_clears_the_previous_label() {
        let mut method = api_key_method();
        method.account_email = Some("old@example.com".to_string());
        let mut flow = new_flow();
        let state = flow.start(&method, OWNER).unwrap();
        assert_eq!(state.account.as_deref(), Some("old@example.com"));
        let flow_id = state.flow_id.clone().unwrap();
        let interaction_id = state.interaction.as_ref().unwrap().id().to_string();
        flow.respond(
            &flow_id,
            &interaction_id,
            ProviderAuthResponse::Credentials {
                values: credential_values(),
            },
        )
        .unwrap();

        let state = flow.succeed(&flow_id, None).unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Succeeded);
        assert_eq!(state.account, None);
    }

    #[test]
    fn debug_output_redacts_secrets_and_codes() {
        let response = ProviderAuthResponse::Credentials {
            values: BTreeMap::from([("api_key".to_string(), "sk-live-SECRET".to_string())]),
        };
        assert!(!format!("{response:?}").contains("sk-live-SECRET"));

        let interaction = ProviderAuthInteraction::DeviceCode {
            id: "device".to_string(),
            url: "https://provider.example/device?secret=SECRET".to_string(),
            user_code: "ABCD-1234".to_string(),
        };
        let debug = format!("{interaction:?}");
        assert!(!debug.contains("ABCD-1234"));
        assert!(!debug.contains("SECRET"));
    }

    #[test]
    fn terminal_output_is_stripped_and_bounded() {
        let interaction = ProviderAuthInteraction::Terminal {
            id: "terminal-1".to_string(),
            output: "\u{1b}[31mcode\u{1b}[0m\u{1b}]0;title\u{7}".to_string(),
        };
        let sanitized = sanitize_interaction(interaction).unwrap();
        match sanitized {
            ProviderAuthInteraction::Terminal { output, .. } => {
                assert_eq!(output, "code");
            }
            other => panic!("expected terminal interaction, got {other:?}"),
        }

        let long = "x".repeat(MAX_TERMINAL_OUTPUT_LEN + 10);
        let sanitized = sanitize_interaction(ProviderAuthInteraction::Terminal {
            id: "terminal-2".to_string(),
            output: long,
        })
        .unwrap();
        match sanitized {
            ProviderAuthInteraction::Terminal { output, .. } => {
                assert_eq!(output.chars().count(), MAX_TERMINAL_OUTPUT_LEN);
            }
            other => panic!("expected terminal interaction, got {other:?}"),
        }
    }

    #[test]
    fn contract_serializes_with_stable_snake_case_shape() {
        let mut flow = new_flow();
        let state = flow.start(&oauth_method(), OWNER).unwrap();
        assert_eq!(state.flow_id.as_deref(), Some("flow-1"));

        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(value["instance_id"], "provider-instance");
        assert_eq!(value["phase"], "starting");
        assert_eq!(value["flow_id"], "flow-1");
        assert_eq!(value["interaction"], serde_json::Value::Null);
        assert_eq!(value["methods"][0]["kind"], "oauth");

        let state = flow
            .present_interaction(
                &state.flow_id.unwrap(),
                ProviderAuthInteraction::Browser {
                    id: "browser-1".to_string(),
                    url: "https://provider.example/authorize".to_string(),
                    accepts_callback: true,
                },
            )
            .unwrap();
        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(value["phase"], "waiting");
        assert_eq!(value["interaction"]["type"], "browser");

        let response: ProviderAuthResponse =
            serde_json::from_str(r#"{"type":"browser","accept":true}"#).unwrap();
        assert_eq!(response, ProviderAuthResponse::Browser { accept: true });
    }

    #[test]
    fn default_constructor_produces_an_opaque_flow_id() {
        let mut flow = ProviderAuthFlow::new("provider-instance", OWNER);
        let state = flow.start(&oauth_method(), OWNER).unwrap();
        let flow_id = state.flow_id.unwrap();
        assert!(!flow_id.is_empty());
        assert_ne!(flow_id, "flow-1");
        assert!(is_safe_token(&flow_id));
    }
}
