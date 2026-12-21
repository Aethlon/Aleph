//! Host wiring for the pure [`crate::provider_auth`] state machine.
//!
//! The state machine owns the contract and the transitions; this module owns
//! the one thing it must not: provider drivers. Two real drivers are wired:
//!
//! * OpenCode device OAuth, reusing the existing `opencode_auth` HTTP client;
//! * OpenCode Go: the same account device OAuth plus a Go personal API key,
//!   validated against the Go endpoint and stored through the encrypted
//!   provider store.
//!
//! The registry is process-global because a provider account is process-global:
//! every window that opens Settings should see the same active flow, and a
//! second window must not start a competing one. A flow belongs to one owner
//! token (`local-ui` for the desktop surface); future remote clients can pass
//! their own owner token through the same commands.

use std::collections::HashMap;
use std::sync::Arc;

use haru_host::async_trait;
use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::provider_auth::{
    AuthField, ProviderAuthFailure, ProviderAuthFlow, ProviderAuthInteraction, ProviderAuthMethod,
    ProviderAuthMethodKind, ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState,
};
use crate::provider_store::ProviderAvailability;

/// The desktop UI is one owner. The string is an identifier, never a secret.
pub const LOCAL_OWNER: &str = "local-ui";
pub const DEVICE_METHOD_ID: &str = "device";
pub const API_KEY_METHOD_ID: &str = "api-key";

#[derive(Debug, Clone)]
pub struct DeviceStartInfo {
    pub flow_id: String,
    pub verification_url: String,
    pub user_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DevicePollOutcome {
    Pending,
    Connected { account: Option<String> },
    Failed { failure: ProviderAuthFailure },
}

/// What a driver returns when a flow begins. An API-key method already has its
/// credential fields in the method descriptor, so it is `Ready`; a device or
/// browser method supplies the one-time interaction.
#[derive(Debug, Clone)]
pub enum DriverStart {
    Ready,
    Device(DeviceStartInfo),
}

/// A provider's account flow, reduced to the operations the host needs.
/// Implementations own their HTTP, validation and credential persistence.
#[async_trait]
pub trait ProviderDriver: Send + Sync {
    fn methods(&self) -> Vec<ProviderAuthMethod>;

    async fn begin(&self) -> Result<DriverStart, ProviderAuthFailure> {
        Ok(DriverStart::Ready)
    }

    /// Complete a credentials interaction. On success the returned string is a
    /// non-secret display label (never the key).
    async fn respond(
        &self,
        _interaction: &ProviderAuthInteraction,
        _response: &ProviderAuthResponse,
    ) -> Result<Option<String>, ProviderAuthFailure> {
        Err(ProviderAuthFailure::Internal)
    }

    async fn poll(&self, _device_flow_id: &str) -> Result<DevicePollOutcome, ProviderAuthFailure> {
        Err(ProviderAuthFailure::Internal)
    }

    async fn logout(&self) -> Result<(), ProviderAuthFailure>;

    /// The display account when the provider is already signed in.
    async fn account(&self) -> Option<String> {
        None
    }
}

struct ManagedFlow {
    flow: ProviderAuthFlow,
    device_flow_id: Option<String>,
}

/// The process-wide provider-auth registry.
pub struct ProviderAuthService {
    flows: Mutex<HashMap<String, ManagedFlow>>,
    drivers: HashMap<String, Arc<dyn ProviderDriver>>,
}

impl ProviderAuthService {
    pub fn new() -> Self {
        Self {
            flows: Mutex::new(HashMap::new()),
            drivers: HashMap::new(),
        }
    }

    /// Register a driver under the provider id the UI uses.
    pub fn register(
        mut self,
        provider: impl Into<String>,
        driver: Arc<dyn ProviderDriver>,
    ) -> Self {
        self.drivers.insert(provider.into(), driver);
        self
    }

    fn driver(&self, provider: &str) -> Result<Arc<dyn ProviderDriver>, String> {
        self.drivers
            .get(provider)
            .cloned()
            .ok_or_else(|| "This provider is not supported here.".to_string())
    }

    fn new_flow(provider: &str, methods: Vec<ProviderAuthMethod>) -> ProviderAuthFlow {
        let mut flow = ProviderAuthFlow::new(provider.to_string(), LOCAL_OWNER);
        flow.set_methods(methods);
        flow
    }

    fn entry<'a>(
        flows: &'a mut HashMap<String, ManagedFlow>,
        provider: &str,
        methods: &[ProviderAuthMethod],
    ) -> &'a mut ManagedFlow {
        flows
            .entry(provider.to_string())
            .or_insert_with(|| ManagedFlow {
                flow: Self::new_flow(provider, methods.to_vec()),
                device_flow_id: None,
            })
    }

    /// Current state, including an account label when the provider is already
    /// signed in outside this process's flow.
    pub async fn status(&self, provider: &str) -> Result<ProviderAuthState, String> {
        let driver = self.driver(provider)?;
        let methods = driver.methods();
        let signed_in = driver.account().await;
        let mut flows = self.flows.lock();
        let managed = Self::entry(&mut flows, provider, &methods);
        let mut state = managed.flow.state();
        match signed_in {
            Some(account) => {
                state.account = Some(account);
                if !state.phase.is_active() {
                    state.phase = ProviderAuthPhase::Succeeded;
                    state.message = Some("Signed in.".to_string());
                }
            }
            None => {
                if !state.phase.is_active() {
                    state.account = None;
                    if state.phase == ProviderAuthPhase::Succeeded {
                        state.phase = ProviderAuthPhase::Idle;
                        state.message = None;
                    }
                }
            }
        }
        Ok(state)
    }

    /// Begin a method. API-key methods return `Waiting` with a credentials
    /// interaction; device methods return `Waiting` with the one-time code.
    pub async fn start(
        &self,
        provider: &str,
        method_id: Option<&str>,
    ) -> Result<ProviderAuthState, String> {
        let driver = self.driver(provider)?;
        let methods = driver.methods();
        let method = match method_id {
            Some(id) => methods
                .iter()
                .find(|method| method.id == id)
                .cloned()
                .ok_or_else(|| "That sign-in method is not available here.".to_string())?,
            None => methods
                .iter()
                .find(|method| method.kind != ProviderAuthMethodKind::External)
                .cloned()
                .ok_or_else(|| "This provider has no in-app sign-in method.".to_string())?,
        };
        let method_kind = method.kind;

        let (flow_id, state) = {
            let mut flows = self.flows.lock();
            let managed = Self::entry(&mut flows, provider, &methods);
            managed
                .flow
                .start(&method, LOCAL_OWNER)
                .map_err(|e| e.to_string())?;
            let flow_id = managed
                .flow
                .active_flow_id()
                .ok_or_else(|| "The sign-in flow could not be started.".to_string())?
                .to_string();
            (flow_id, managed.flow.state())
        };

        if method_kind == ProviderAuthMethodKind::ApiKey {
            return Ok(state);
        }

        let started = match driver.begin().await {
            Ok(DriverStart::Device(started)) => started,
            Ok(DriverStart::Ready) => {
                let mut flows = self.flows.lock();
                let managed = Self::entry(&mut flows, provider, &methods);
                return managed
                    .flow
                    .fail(&flow_id, ProviderAuthFailure::Internal)
                    .map_err(|e| e.to_string());
            }
            Err(failure) => {
                let mut flows = self.flows.lock();
                let managed = Self::entry(&mut flows, provider, &methods);
                return managed
                    .flow
                    .fail(&flow_id, failure)
                    .map_err(|e| e.to_string());
            }
        };

        let mut flows = self.flows.lock();
        let managed = Self::entry(&mut flows, provider, &methods);
        managed.device_flow_id = Some(started.flow_id);
        let presented = managed.flow.present_interaction(
            &flow_id,
            ProviderAuthInteraction::DeviceCode {
                id: DEVICE_METHOD_ID.to_string(),
                url: started.verification_url,
                user_code: started.user_code,
            },
        );
        if presented.is_err() {
            let _ = managed.flow.fail(&flow_id, ProviderAuthFailure::Internal);
        }
        presented.map_err(|e| e.to_string())
    }

    /// Answer a credentials interaction and settle the flow from the driver.
    pub async fn respond(
        &self,
        provider: &str,
        flow_id: &str,
        interaction_id: &str,
        response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, String> {
        let driver = self.driver(provider)?;
        let (interaction, state) = {
            let mut flows = self.flows.lock();
            let managed = flows
                .get_mut(provider)
                .ok_or_else(|| "No provider sign-in is in progress.".to_string())?;
            let interaction = managed
                .flow
                .state()
                .interaction
                .ok_or_else(|| "Sign-in is not waiting for a response.".to_string())?;
            let state = managed
                .flow
                .respond(flow_id, interaction_id, response.clone())
                .map_err(|e| e.to_string())?;
            (interaction, state)
        };
        if state.phase != ProviderAuthPhase::Verifying {
            return Ok(state);
        }

        match driver.respond(&interaction, &response).await {
            Ok(account) => {
                let mut flows = self.flows.lock();
                let managed = flows
                    .get_mut(provider)
                    .ok_or_else(|| "No provider sign-in is in progress.".to_string())?;
                managed
                    .flow
                    .succeed(flow_id, account)
                    .map_err(|e| e.to_string())
            }
            Err(failure) => {
                let mut flows = self.flows.lock();
                let managed = flows
                    .get_mut(provider)
                    .ok_or_else(|| "No provider sign-in is in progress.".to_string())?;
                managed
                    .flow
                    .fail(flow_id, failure)
                    .map_err(|e| e.to_string())
            }
        }
    }

    /// Poll a device flow once. A completed poll settles the state machine.
    pub async fn poll(&self, provider: &str, flow_id: &str) -> Result<ProviderAuthState, String> {
        let driver = self.driver(provider)?;
        let device_flow_id = {
            let flows = self.flows.lock();
            let managed = flows
                .get(provider)
                .ok_or_else(|| "No provider sign-in is in progress.".to_string())?;
            if managed.flow.active_flow_id() != Some(flow_id) {
                return Err("That sign-in flow is no longer active.".to_string());
            }
            managed
                .device_flow_id
                .clone()
                .ok_or_else(|| "The provider sign-in is no longer active.".to_string())?
        };

        let outcome = driver.poll(&device_flow_id).await;
        let mut flows = self.flows.lock();
        let managed = flows
            .get_mut(provider)
            .ok_or_else(|| "No provider sign-in is in progress.".to_string())?;
        match outcome {
            Ok(DevicePollOutcome::Pending) => Ok(managed.flow.state()),
            Ok(DevicePollOutcome::Connected { account }) => managed
                .flow
                .succeed(flow_id, account)
                .map_err(|e| e.to_string()),
            Ok(DevicePollOutcome::Failed { failure }) => managed
                .flow
                .fail(flow_id, failure)
                .map_err(|e| e.to_string()),
            Err(failure) => managed
                .flow
                .fail(flow_id, failure)
                .map_err(|e| e.to_string()),
        }
    }

    pub fn cancel(&self, provider: &str, flow_id: &str) -> Result<ProviderAuthState, String> {
        let mut flows = self.flows.lock();
        let managed = flows
            .get_mut(provider)
            .ok_or_else(|| "No provider sign-in is in progress.".to_string())?;
        managed.device_flow_id = None;
        managed.flow.cancel(flow_id).map_err(|e| e.to_string())
    }

    /// Clear local state and ask the provider to invalidate the credential.
    pub async fn logout(&self, provider: &str) -> Result<ProviderAuthState, String> {
        let driver = self.driver(provider)?;
        let methods = driver.methods();
        let state = {
            let mut flows = self.flows.lock();
            let managed = Self::entry(&mut flows, provider, &methods);
            managed.device_flow_id = None;
            managed.flow.logout()
        };
        driver
            .logout()
            .await
            .map_err(|e| e.user_message().to_string())?;
        Ok(state)
    }
}

impl Default for ProviderAuthService {
    fn default() -> Self {
        Self::new()
    }
}

// -- OpenCode device driver --------------------------------------------------

pub struct OpenCodeDriver;

#[async_trait]
impl ProviderDriver for OpenCodeDriver {
    fn methods(&self) -> Vec<ProviderAuthMethod> {
        vec![ProviderAuthMethod {
            id: DEVICE_METHOD_ID.to_string(),
            name: "OpenCode account".to_string(),
            description: "Sign in with the OpenCode account used by OpenCode Desktop. No API key is copied or shown.".to_string(),
            kind: ProviderAuthMethodKind::Device,
            fields: Vec::new(),
            can_remove: false,
            account_email: None,
            help_url: None,
        }]
    }

    async fn begin(&self) -> Result<DriverStart, ProviderAuthFailure> {
        let start = crate::opencode_auth::opencode_auth_start()
            .await
            .map_err(|_| ProviderAuthFailure::Network)?;
        Ok(DriverStart::Device(DeviceStartInfo {
            flow_id: start.flow_id,
            verification_url: start.verification_url,
            user_code: start.user_code,
        }))
    }

    async fn poll(&self, device_flow_id: &str) -> Result<DevicePollOutcome, ProviderAuthFailure> {
        let poll = crate::opencode_auth::opencode_auth_poll(device_flow_id.to_string())
            .await
            .map_err(|_| ProviderAuthFailure::Network)?;
        match poll.status.as_str() {
            "connected" => Ok(DevicePollOutcome::Connected {
                account: poll
                    .account
                    .and_then(|account| account.email.or(account.org_name)),
            }),
            "pending" => Ok(DevicePollOutcome::Pending),
            _ => Ok(DevicePollOutcome::Failed {
                failure: ProviderAuthFailure::Rejected,
            }),
        }
    }

    async fn logout(&self) -> Result<(), ProviderAuthFailure> {
        crate::opencode_auth::opencode_auth_logout().map_err(|_| ProviderAuthFailure::Internal)
    }

    async fn account(&self) -> Option<String> {
        crate::opencode_auth::opencode_auth_status()
            .ok()
            .filter(|account| account.connected)
            .and_then(|account| account.email.or(account.org_name))
    }
}

// -- API-key driver ----------------------------------------------------------

/// One API-key provider. The key is validated against the provider's models
/// endpoint before it is written, and is never returned in state or errors.
pub struct ApiKeyDriver {
    provider: String,
    base_url: String,
    model: String,
    method_name: String,
    description: String,
}

impl ApiKeyDriver {
    pub fn new(
        provider: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
        method_name: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            base_url: base_url.into(),
            model: model.into(),
            method_name: method_name.into(),
            description: description.into(),
        }
    }

    pub fn opencode_go() -> Self {
        let preset = crate::provider_models::preset("opencode-go");
        Self::new(
            "opencode-go",
            preset
                .as_ref()
                .map(|p| p.base_url.clone())
                .unwrap_or_else(|| "https://opencode.ai/inference/go/openai/v1".to_string()),
            preset
                .as_ref()
                .map(|p| p.default_model)
                .unwrap_or("deepseek-v4.1-flash"),
            "OpenCode Go API key",
            "Paste a Go personal API key from the OpenCode Console. It is validated against the Go endpoint before saving.",
        )
    }

    pub fn openai() -> Self {
        let preset = crate::provider_models::preset("openai").expect("built-in OpenAI preset");
        Self::new(
            "openai",
            preset.base_url,
            preset.default_model,
            "OpenAI API key",
            "Connect a key from the OpenAI Platform to use models available to your API project.",
        )
    }

    fn from_preset(provider: &str, method_name: &str, description: &str) -> Self {
        let preset = crate::provider_models::preset(provider)
            .unwrap_or_else(|| panic!("built-in {provider} preset"));
        Self::new(
            provider,
            preset.base_url,
            preset.default_model,
            method_name,
            description,
        )
    }

    pub fn commandcode() -> Self {
        Self::from_preset(
            "commandcode",
            "Command Code API key",
            "Create a Provider API key in Command Code Studio. The same key works for the CLI and Provider API. Go plan usage is separate: without credits or GOAT, the key is saved but models stay unavailable.",
        )
    }

    pub fn kimi_code() -> Self {
        Self::from_preset(
            "kimi-code",
            "Kimi Code key",
            "Paste a Kimi Code key (sk-kimi-…) from kimi.com/code. Kimi Code keys are separate from Moonshot platform keys and only work on the coding endpoint.",
        )
    }

    pub fn fireworks() -> Self {
        Self::from_preset(
            "fireworks",
            "Fireworks API key",
            "Paste a Fireworks API key (fw_…) to use open models on the Fireworks inference API, including Nexus Auto routing (`auto`). The key is validated against the serverless model list before saving.",
        )
    }

    pub fn glm_coding() -> Self {
        Self::from_preset(
            "glm-coding",
            "GLM Coding Plan key",
            "Paste a Z.AI key with an active GLM Coding Plan. The coding endpoint is separate from the general pay-as-you-go API key.",
        )
    }
}

/// Prove that the key can run the model on the plan, not merely list models.
async fn validate_inference(
    base_url: &str,
    key: &str,
    model: &str,
) -> Result<(), ProviderAuthFailure> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|_| ProviderAuthFailure::Network)?;
    let response = client
        .post(format!(
            "{}/chat/completions",
            base_url.trim_end_matches('/')
        ))
        .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")))
        .bearer_auth(key)
        .json(&serde_json::json!({
            "model": model,
            "messages": [{ "role": "user", "content": "ping" }],
            "max_tokens": 1,
            "stream": false,
        }))
        .send()
        .await
        .map_err(|_| ProviderAuthFailure::Network)?;
    match response.status().as_u16() {
        200..=299 => Ok(()),
        // A valid key at its rate limit is still a linked account; the run
        // path will surface the limit with the provider's own message.
        429 => Ok(()),
        401 | 403 | 400 => Err(ProviderAuthFailure::Rejected),
        _ => Err(ProviderAuthFailure::Network),
    }
}

#[async_trait]
impl ProviderDriver for ApiKeyDriver {
    fn methods(&self) -> Vec<ProviderAuthMethod> {
        vec![ProviderAuthMethod {
            id: API_KEY_METHOD_ID.to_string(),
            name: self.method_name.clone(),
            description: self.description.clone(),
            kind: ProviderAuthMethodKind::ApiKey,
            fields: vec![AuthField {
                name: "api_key".to_string(),
                label: "API key".to_string(),
                secret: true,
            }],
            can_remove: true,
            account_email: None,
            help_url: (self.provider == "commandcode")
                .then(|| "https://commandcode.ai/settings/keys".to_string()),
        }]
    }

    async fn respond(
        &self,
        interaction: &ProviderAuthInteraction,
        response: &ProviderAuthResponse,
    ) -> Result<Option<String>, ProviderAuthFailure> {
        if !matches!(interaction, ProviderAuthInteraction::Credentials { .. }) {
            return Err(ProviderAuthFailure::Internal);
        }
        let ProviderAuthResponse::Credentials { values } = response else {
            return Err(ProviderAuthFailure::Internal);
        };
        let key = values
            .get("api_key")
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
            .ok_or(ProviderAuthFailure::Rejected)?;

        let (model, availability, availability_reason) = if self.provider == "openai" {
            let models = crate::provider_models::fetch_models("openai", &self.base_url, Some(key))
                .await
                .map_err(|_| ProviderAuthFailure::Rejected)?;
            let eligible = models
                .iter()
                .find(|model| model.id == self.model)
                .or_else(|| {
                    models.iter().find(|model| {
                        let id = model.id.as_str();
                        (id.starts_with("gpt-") || id.starts_with("o3") || id.starts_with("o4"))
                            && ![
                                "audio",
                                "realtime",
                                "search",
                                "transcribe",
                                "tts",
                                "image",
                                "codex",
                            ]
                            .iter()
                            .any(|kind| id.contains(*kind))
                    })
                });
            (
                Some(eligible.ok_or(ProviderAuthFailure::Rejected)?.id.clone()),
                ProviderAvailability::Available,
                None,
            )
        } else if self.provider == "fireworks" {
            // The serverless coding list is fetched with the Bearer key, so a
            // successful fetch authenticates it. The parsed list always
            // carries `auto` (Nexus Auto) first; fall back to its first model.
            let models =
                crate::provider_models::fetch_models("fireworks", &self.base_url, Some(key))
                    .await
                    .map_err(|_| ProviderAuthFailure::Rejected)?;
            let model = models
                .iter()
                .find(|model| model.id == self.model)
                .or_else(|| models.first())
                .ok_or(ProviderAuthFailure::Rejected)?
                .id
                .clone();
            (Some(model), ProviderAvailability::Available, None)
        } else if self.provider == "commandcode" {
            // Command Code's `/models` is public, so only a real chat probe
            // can distinguish an accepted key with a plan gate from a bad key.
            let probe = crate::provider_store::probe_entitlement(
                &self.provider,
                &self.base_url,
                key,
                Some(&self.model),
            )
            .await;
            match probe.availability {
                ProviderAvailability::Available | ProviderAvailability::ModelsUnavailable => (
                    probe.model.or_else(|| Some(self.model.clone())),
                    probe.availability,
                    probe.reason,
                ),
                ProviderAvailability::InvalidCredential => {
                    return Err(ProviderAuthFailure::Rejected);
                }
                ProviderAvailability::NetworkUnavailable => {
                    return Err(ProviderAuthFailure::Network);
                }
            }
        } else {
            let probe = crate::provider_store::commands::provider_detect(
                self.base_url.clone(),
                Some(key.to_string()),
            )
            .await
            .map_err(|_| ProviderAuthFailure::Network)?;
            if probe["ok"].as_bool() != Some(true) {
                return Err(ProviderAuthFailure::Rejected);
            }
            // The live model list is authoritative. Keep the preset default
            // when it is eligible; otherwise use the first model the endpoint
            // actually serves instead of saving an id that will 404.
            let live: Vec<&serde_json::Value> = probe["models"]
                .as_array()
                .map(|models| models.iter().collect())
                .unwrap_or_default();
            let chosen = live
                .iter()
                .find_map(|row| {
                    let id = row.get("id").and_then(|v| v.as_str())?;
                    (id == self.model).then(|| id.to_string())
                })
                .or_else(|| {
                    live.iter()
                        .find_map(|row| row.get("id").and_then(|v| v.as_str()).map(str::to_string))
                });
            let model = chosen.or_else(|| {
                probe["model_count"]
                    .as_u64()
                    .filter(|count| *count == 0)
                    .map(|_| self.model.clone())
            });
            // Kimi Code and GLM Coding keys are plan-specific too; a listing
            // alone does not prove the key can run the model.
            if matches!(self.provider.as_str(), "kimi-code" | "glm-coding") {
                let Some(model) = model.as_deref() else {
                    return Err(ProviderAuthFailure::Rejected);
                };
                validate_inference(&self.base_url, key, model).await?;
            }
            (model, ProviderAvailability::Available, None)
        };

        crate::provider_store::commands::provider_set(
            self.provider.clone(),
            Some(key.to_string()),
            Some(self.base_url.clone()),
            model,
        )
        .await
        .map_err(|_| ProviderAuthFailure::Internal)?;
        if availability != ProviderAvailability::Available {
            if crate::provider_store::set_availability(
                &self.provider,
                availability,
                availability_reason,
            )
            .is_err()
            {
                let _ =
                    crate::provider_store::commands::provider_clear(self.provider.clone()).await;
                return Err(ProviderAuthFailure::Internal);
            }
        }
        Ok(Some(self.method_name.clone()))
    }

    async fn logout(&self) -> Result<(), ProviderAuthFailure> {
        crate::provider_store::commands::provider_clear(self.provider.clone())
            .await
            .map_err(|_| ProviderAuthFailure::Internal)
    }

    async fn account(&self) -> Option<String> {
        crate::provider_store::get_credential(&self.provider)
            .map(|credential| credential.api_key.is_some())
            .filter(|has_key| *has_key)
            .map(|_| self.method_name.clone())
    }
}

// -- OpenCode Go driver ------------------------------------------------------

/// OpenCode Go signs in with the OpenCode account (device flow, as in OpenCode
/// `/connect`) or a Go personal API key. The account mirror into the Go row
/// preserves an existing key, so connecting either way never overwrites the
/// other.
pub struct OpenCodeGoDriver {
    device: OpenCodeDriver,
    api_key: ApiKeyDriver,
}

impl OpenCodeGoDriver {
    pub fn new() -> Self {
        Self {
            device: OpenCodeDriver,
            api_key: ApiKeyDriver::opencode_go(),
        }
    }
}

#[async_trait]
impl ProviderDriver for OpenCodeGoDriver {
    fn methods(&self) -> Vec<ProviderAuthMethod> {
        let mut methods = self.device.methods();
        methods.extend(self.api_key.methods());
        methods
    }

    async fn begin(&self) -> Result<DriverStart, ProviderAuthFailure> {
        self.device.begin().await
    }

    async fn poll(&self, device_flow_id: &str) -> Result<DevicePollOutcome, ProviderAuthFailure> {
        self.device.poll(device_flow_id).await
    }

    async fn respond(
        &self,
        interaction: &ProviderAuthInteraction,
        response: &ProviderAuthResponse,
    ) -> Result<Option<String>, ProviderAuthFailure> {
        self.api_key.respond(interaction, response).await
    }

    /// Clears only the `opencode-go` credential row. The OpenCode account and
    /// the Zen row are not this provider's to remove.
    async fn logout(&self) -> Result<(), ProviderAuthFailure> {
        self.api_key.logout().await
    }

    async fn account(&self) -> Option<String> {
        if let Some(account) = self.device.account().await {
            return Some(account);
        }
        crate::provider_store::get_credential("opencode-go")
            .map(|credential| credential.api_key.is_some())
            .filter(|has_key| *has_key)
            .map(|_| "OpenCode Go".to_string())
    }
}

// -- GitHub Copilot driver ---------------------------------------------------

/// GitHub Copilot accepts a fine-grained GitHub token with the
/// `Copilot Requests` account permission. The token itself is the long-lived
/// credential; GitHub's `/copilot_internal/user` response tells us which
/// Copilot host serves this account, so a Business/Enterprise token is never
/// sent to the public host. This is the documented token path; an OAuth
/// device flow is deliberately not offered until HARU has its own registered
/// GitHub OAuth app client id.
pub struct GitHubCopilotDriver;

impl GitHubCopilotDriver {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct CopilotUser {
    #[serde(default)]
    login: Option<String>,
    #[serde(default)]
    chat_enabled: Option<bool>,
    #[serde(default)]
    endpoints: Option<CopilotEndpoints>,
}

#[derive(Debug, Deserialize)]
struct CopilotEndpoints {
    #[serde(default)]
    api: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CopilotModelList {
    #[serde(default)]
    data: Vec<CopilotModel>,
}

#[derive(Debug, Deserialize)]
struct CopilotModel {
    id: String,
    #[serde(default)]
    supported_endpoints: Option<Vec<String>>,
}

fn copilot_client() -> Result<reqwest::Client, ProviderAuthFailure> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(crate::provider_models::same_origin_redirect_policy())
        .build()
        .map_err(|_| ProviderAuthFailure::Network)
}

/// GitHub error bodies are untrusted provider text. Only a bounded prefix is
/// ever inspected, and it is never returned or logged: the classifier maps it
/// to static messages, so a token echoed by GitHub cannot reach the user.
const COPILOT_ERROR_BODY_LIMIT: usize = 1024;

fn bounded_error_body(body: &str) -> &str {
    if body.len() <= COPILOT_ERROR_BODY_LIMIT {
        return body;
    }
    let mut end = COPILOT_ERROR_BODY_LIMIT;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    &body[..end]
}

/// Classic `ghp_` PATs are rejected before any network call: the Copilot API
/// does not accept them. Fine-grained `github_pat_`, OAuth `gho_` and GitHub
/// App user `ghu_` tokens are the documented forms; other forms are left to
/// GitHub to validate.
fn copilot_token_prefix_failure(token: &str) -> Option<ProviderAuthFailure> {
    token
        .starts_with("ghp_")
        .then_some(ProviderAuthFailure::UnsupportedToken)
}

/// Pure status + bounded-body classifier for the Copilot API, so every
/// message is testable without network or a real token.
fn copilot_api_failure(status: u16, body: &str) -> ProviderAuthFailure {
    let body = bounded_error_body(body).to_ascii_lowercase();
    let mentions_permission = body.contains("copilot requests") || body.contains("permission");
    match status {
        401 => ProviderAuthFailure::TokenRejected,
        403 if mentions_permission => ProviderAuthFailure::MissingPermission,
        403 if body.contains("quota") => ProviderAuthFailure::QuotaExceeded,
        403 => ProviderAuthFailure::NoAccess,
        404 => ProviderAuthFailure::Unavailable,
        429 => ProviderAuthFailure::QuotaExceeded,
        _ => ProviderAuthFailure::Network,
    }
}

fn copilot_seat_failure(chat_enabled: Option<bool>) -> Option<ProviderAuthFailure> {
    (chat_enabled == Some(false)).then_some(ProviderAuthFailure::NoSeat)
}

/// Read a failed response into the static classifier. The body stays local.
async fn copilot_response_failure(response: reqwest::Response) -> ProviderAuthFailure {
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    copilot_api_failure(status, &body)
}

async fn copilot_user(token: &str) -> Result<CopilotUser, ProviderAuthFailure> {
    let response = copilot_client()?
        .get("https://api.github.com/copilot_internal/user")
        .header("Accept", "application/json")
        .header("X-GitHub-Api-Version", "2025-04-01")
        .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| ProviderAuthFailure::Network)?;
    match response.status().as_u16() {
        200 => response
            .json::<CopilotUser>()
            .await
            .map_err(|_| ProviderAuthFailure::Internal),
        _ => Err(copilot_response_failure(response).await),
    }
}

fn copilot_model_is_chat(model: &CopilotModel) -> bool {
    match model.supported_endpoints.as_deref() {
        Some(endpoints) => endpoints
            .iter()
            .any(|endpoint| endpoint == "/chat/completions"),
        None => true,
    }
}

// `/models` and `/chat/completions` are the Copilot client surface, not
// GitHub's documented public REST API. The version header below follows
// reference Copilot clients; it remains live-unverified until tested against a
// real seat.
async fn copilot_models(
    endpoint: &str,
    token: &str,
) -> Result<Vec<CopilotModel>, ProviderAuthFailure> {
    let response = copilot_client()?
        .get(format!("{}/models", endpoint.trim_end_matches('/')))
        .header("Accept", "application/json")
        .header("X-GitHub-Api-Version", "2026-08-01")
        .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| ProviderAuthFailure::Network)?;
    match response.status().as_u16() {
        200 => response
            .json::<CopilotModelList>()
            .await
            .map_err(|_| ProviderAuthFailure::Internal)
            .map(|list| {
                list.data
                    .into_iter()
                    .filter(copilot_model_is_chat)
                    .collect()
            }),
        _ => Err(copilot_response_failure(response).await),
    }
}

#[async_trait]
impl ProviderDriver for GitHubCopilotDriver {
    fn methods(&self) -> Vec<ProviderAuthMethod> {
        vec![ProviderAuthMethod {
            id: "pat".to_string(),
            name: "GitHub Copilot token".to_string(),
            description: "Use a user-owned fine-grained GitHub token (github_pat_…) with the Copilot Requests permission, an OAuth token, or a GitHub App user token. Classic ghp_ tokens are not supported. Copilot Free, Pro, Business and Enterprise are supported, subject to the account's Copilot plan limits and the token's Copilot Requests permission. HARU validates the Copilot seat and never returns the token.".to_string(),
            kind: ProviderAuthMethodKind::ApiKey,
            fields: vec![AuthField {
                name: "github_token".to_string(),
                label: "GitHub fine-grained token".to_string(),
                secret: true,
            }],
            can_remove: true,
            account_email: None,
            help_url: Some("https://github.com/settings/personal-access-tokens/new".to_string()),
        }]
    }

    async fn respond(
        &self,
        interaction: &ProviderAuthInteraction,
        response: &ProviderAuthResponse,
    ) -> Result<Option<String>, ProviderAuthFailure> {
        if !matches!(interaction, ProviderAuthInteraction::Credentials { .. }) {
            return Err(ProviderAuthFailure::Internal);
        }
        let ProviderAuthResponse::Credentials { values } = response else {
            return Err(ProviderAuthFailure::Internal);
        };
        let token = values
            .get("github_token")
            .map(|token| token.trim())
            .filter(|token| !token.is_empty())
            .ok_or(ProviderAuthFailure::Rejected)?;
        if let Some(failure) = copilot_token_prefix_failure(token) {
            return Err(failure);
        }

        let user = copilot_user(token).await?;
        if let Some(failure) = copilot_seat_failure(user.chat_enabled) {
            return Err(failure);
        }
        // Never trust a discovered endpoint as a URL. Only the exact official
        // Copilot API origins are accepted; a malformed or spoofed value is a
        // hard failure, not a reason to fall back.
        let endpoint = match user
            .endpoints
            .as_ref()
            .and_then(|endpoints| endpoints.api.as_deref())
        {
            Some(raw) => crate::provider_models::validate_github_copilot_api_base(raw)
                .map_err(|_| ProviderAuthFailure::Rejected)?,
            None => "https://api.githubcopilot.com".to_string(),
        };
        let models = copilot_models(&endpoint, token).await?;
        let model = models
            .iter()
            .find(|model| model.id == "gpt-4.1")
            .or_else(|| models.first())
            .map(|model| model.id.clone())
            .ok_or(ProviderAuthFailure::Rejected)?;

        crate::provider_store::commands::provider_set(
            "github-copilot".to_string(),
            Some(token.to_string()),
            Some(endpoint),
            Some(model),
        )
        .await
        .map_err(|_| ProviderAuthFailure::Internal)?;
        Ok(Some(
            user.login.unwrap_or_else(|| "GitHub Copilot".to_string()),
        ))
    }

    async fn logout(&self) -> Result<(), ProviderAuthFailure> {
        crate::provider_store::commands::provider_clear("github-copilot".to_string())
            .await
            .map_err(|_| ProviderAuthFailure::Internal)
    }

    async fn account(&self) -> Option<String> {
        crate::provider_store::get_credential("github-copilot").and_then(|credential| {
            let endpoint_ok = match credential.base_url.as_deref() {
                Some(base) => {
                    crate::provider_models::validate_github_copilot_api_base(base).is_ok()
                }
                None => true,
            };
            (credential.api_key.is_some() && endpoint_ok).then(|| "GitHub Copilot".to_string())
        })
    }
}

lazy_static! {
    static ref GLOBAL: ProviderAuthService = ProviderAuthService::new()
        .register("opencode", Arc::new(OpenCodeDriver))
        .register("openai", Arc::new(ApiKeyDriver::openai()))
        .register("opencode-go", Arc::new(OpenCodeGoDriver::new()))
        .register("commandcode", Arc::new(ApiKeyDriver::commandcode()))
        .register("kimi-code", Arc::new(ApiKeyDriver::kimi_code()))
        .register("fireworks", Arc::new(ApiKeyDriver::fireworks()))
        .register("glm-coding", Arc::new(ApiKeyDriver::glm_coding()))
        .register("github-copilot", Arc::new(GitHubCopilotDriver::new()));
}

pub fn global() -> &'static ProviderAuthService {
    &GLOBAL
}

// -- Tauri commands ----------------------------------------------------------

#[tauri::command]
pub async fn provider_auth_status(provider: String) -> Result<ProviderAuthState, String> {
    global().status(&provider).await
}

#[tauri::command]
pub async fn provider_auth_start(
    provider: String,
    method_id: Option<String>,
) -> Result<ProviderAuthState, String> {
    global().start(&provider, method_id.as_deref()).await
}

#[tauri::command]
pub async fn provider_auth_poll(
    provider: String,
    flow_id: String,
) -> Result<ProviderAuthState, String> {
    global().poll(&provider, &flow_id).await
}

#[tauri::command]
pub async fn provider_auth_respond(
    provider: String,
    flow_id: String,
    interaction_id: String,
    response: ProviderAuthResponse,
) -> Result<ProviderAuthState, String> {
    global()
        .respond(&provider, &flow_id, &interaction_id, response)
        .await
}

#[tauri::command]
pub fn provider_auth_cancel(
    provider: String,
    flow_id: String,
) -> Result<ProviderAuthState, String> {
    global().cancel(&provider, &flow_id)
}

#[tauri::command]
pub async fn provider_auth_logout(provider: String) -> Result<ProviderAuthState, String> {
    global().logout(&provider).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU8, Ordering};

    struct FakeDeviceDriver {
        phase: AtomicU8,
    }

    #[async_trait]
    impl ProviderDriver for FakeDeviceDriver {
        fn methods(&self) -> Vec<ProviderAuthMethod> {
            vec![ProviderAuthMethod {
                id: DEVICE_METHOD_ID.to_string(),
                name: "Fake device".to_string(),
                description: "Fake device sign-in".to_string(),
                kind: ProviderAuthMethodKind::Device,
                fields: Vec::new(),
                can_remove: false,
                account_email: None,
                help_url: None,
            }]
        }

        async fn begin(&self) -> Result<DriverStart, ProviderAuthFailure> {
            self.phase.store(1, Ordering::SeqCst);
            Ok(DriverStart::Device(DeviceStartInfo {
                flow_id: "device-1".to_string(),
                verification_url: "https://example.com/device".to_string(),
                user_code: "ABCD-EFGH".to_string(),
            }))
        }

        async fn poll(
            &self,
            _device_flow_id: &str,
        ) -> Result<DevicePollOutcome, ProviderAuthFailure> {
            let phase = self.phase.fetch_add(1, Ordering::SeqCst);
            if phase < 2 {
                Ok(DevicePollOutcome::Pending)
            } else {
                Ok(DevicePollOutcome::Connected {
                    account: Some("person@example.com".to_string()),
                })
            }
        }

        async fn logout(&self) -> Result<(), ProviderAuthFailure> {
            self.phase.store(0, Ordering::SeqCst);
            Ok(())
        }
    }

    struct FakeApiKeyDriver;

    #[async_trait]
    impl ProviderDriver for FakeApiKeyDriver {
        fn methods(&self) -> Vec<ProviderAuthMethod> {
            vec![ProviderAuthMethod {
                id: API_KEY_METHOD_ID.to_string(),
                name: "Fake API key".to_string(),
                description: "Fake key sign-in".to_string(),
                kind: ProviderAuthMethodKind::ApiKey,
                fields: vec![AuthField {
                    name: "api_key".to_string(),
                    label: "API key".to_string(),
                    secret: true,
                }],
                can_remove: true,
                account_email: None,
                help_url: None,
            }]
        }

        async fn respond(
            &self,
            _interaction: &ProviderAuthInteraction,
            response: &ProviderAuthResponse,
        ) -> Result<Option<String>, ProviderAuthFailure> {
            match response {
                ProviderAuthResponse::Credentials { values } if values.contains_key("api_key") => {
                    Ok(Some("Fake API account".to_string()))
                }
                _ => Err(ProviderAuthFailure::Rejected),
            }
        }

        async fn logout(&self) -> Result<(), ProviderAuthFailure> {
            Ok(())
        }
    }

    fn device_service() -> ProviderAuthService {
        ProviderAuthService::new().register(
            "fake",
            Arc::new(FakeDeviceDriver {
                phase: AtomicU8::new(0),
            }),
        )
    }

    fn api_service() -> ProviderAuthService {
        ProviderAuthService::new().register("fake-api", Arc::new(FakeApiKeyDriver))
    }

    #[tokio::test]
    async fn start_presents_the_device_code_and_poll_settles_it() {
        let service = device_service();
        let started = service.start("fake", None).await.expect("start");
        assert_eq!(started.phase, ProviderAuthPhase::Waiting);
        assert!(matches!(
            started.interaction,
            Some(ProviderAuthInteraction::DeviceCode { .. })
        ));
        let flow_id = started.flow_id.clone().expect("flow id");

        let pending = service.poll("fake", &flow_id).await.expect("pending");
        assert_eq!(pending.phase, ProviderAuthPhase::Waiting);

        let connected = service.poll("fake", &flow_id).await.expect("connected");
        assert_eq!(connected.phase, ProviderAuthPhase::Succeeded);
        assert_eq!(connected.account.as_deref(), Some("person@example.com"));
    }

    #[tokio::test]
    async fn an_api_key_start_waits_for_credentials_and_respond_succeeds() {
        let service = api_service();
        let started = service.start("fake-api", None).await.expect("start");
        assert_eq!(started.phase, ProviderAuthPhase::Waiting);
        let interaction = started.interaction.clone().expect("credentials");
        let ProviderAuthInteraction::Credentials { fields, .. } = &interaction else {
            panic!("expected credentials interaction");
        };
        assert_eq!(fields[0].name, "api_key");
        assert!(fields[0].secret);

        let mut values = BTreeMap::new();
        values.insert("api_key".to_string(), "test-key".to_string());
        let responded = service
            .respond(
                "fake-api",
                &started.flow_id.expect("flow"),
                interaction.id(),
                ProviderAuthResponse::Credentials { values },
            )
            .await
            .expect("respond");
        assert_eq!(responded.phase, ProviderAuthPhase::Succeeded);
        assert_eq!(responded.account.as_deref(), Some("Fake API account"));
    }

    #[tokio::test]
    async fn an_api_key_flow_can_be_cancelled_before_a_key_is_entered() {
        let service = api_service();
        let started = service.start("fake-api", None).await.expect("start");
        let flow_id = started.flow_id.expect("flow");
        let cancelled = service.cancel("fake-api", &flow_id).expect("cancel");
        assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    }

    #[tokio::test]
    async fn a_stale_flow_id_is_rejected() {
        let service = device_service();
        let started = service.start("fake", None).await.expect("start");
        service
            .cancel("fake", &started.flow_id.expect("flow"))
            .expect("cancel");
        assert!(service.poll("fake", "flow-old").await.is_err());
    }

    #[tokio::test]
    async fn cancel_is_terminal_and_logout_clears_the_account() {
        let service = device_service();
        let started = service.start("fake", None).await.expect("start");
        let flow_id = started.flow_id.expect("flow");
        let cancelled = service.cancel("fake", &flow_id).expect("cancel");
        assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
        let logged_out = service.logout("fake").await.expect("logout");
        assert_eq!(logged_out.phase, ProviderAuthPhase::Idle);
        assert!(logged_out.account.is_none());
    }

    #[tokio::test]
    async fn a_second_start_is_refused_while_the_first_is_active() {
        let service = device_service();
        service.start("fake", None).await.expect("start");
        assert!(service.start("fake", None).await.is_err());
    }

    #[tokio::test]
    async fn unknown_providers_are_refused() {
        let service = device_service();
        assert!(service.status("nope").await.is_err());
        assert!(service.start("nope", None).await.is_err());
    }

    #[test]
    fn openai_api_key_driver_still_exposes_the_standard_api_key_method() {
        // The user-facing OpenAI path remains API-key only. This test pins the
        // method shape while the coding-plan providers are added alongside it.
        let methods = ApiKeyDriver::openai().methods();
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].id, API_KEY_METHOD_ID);
        assert_eq!(methods[0].kind, ProviderAuthMethodKind::ApiKey);
        assert_eq!(methods[0].fields[0].name, "api_key");
        assert!(methods[0].description.contains("OpenAI Platform"));
    }

    #[test]
    fn fireworks_api_key_driver_exposes_the_standard_api_key_method() {
        let driver = ApiKeyDriver::fireworks();
        assert_eq!(driver.provider, "fireworks");
        assert_eq!(driver.base_url, "https://api.fireworks.ai/inference/v1");
        assert_eq!(driver.model, "auto");
        let methods = driver.methods();
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].id, API_KEY_METHOD_ID);
        assert_eq!(methods[0].kind, ProviderAuthMethodKind::ApiKey);
        assert_eq!(methods[0].name, "Fireworks API key");
        assert_eq!(methods[0].fields[0].name, "api_key");
        assert!(methods[0].fields[0].secret);
        assert!(methods[0].description.contains("fw_"));
        assert!(methods[0].description.contains("Nexus Auto"));
    }

    #[test]
    fn opencode_go_driver_exposes_the_account_then_the_api_key_method() {
        let methods = OpenCodeGoDriver::new().methods();
        assert_eq!(methods.len(), 2);
        assert_eq!(methods[0].id, DEVICE_METHOD_ID);
        assert_eq!(methods[0].kind, ProviderAuthMethodKind::Device);
        assert_eq!(methods[1].id, API_KEY_METHOD_ID);
        assert_eq!(methods[1].kind, ProviderAuthMethodKind::ApiKey);
    }

    #[test]
    fn github_copilot_exposes_one_secret_token_method() {
        let methods = GitHubCopilotDriver::new().methods();
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].kind, ProviderAuthMethodKind::ApiKey);
        assert_eq!(methods[0].fields.len(), 1);
        assert_eq!(methods[0].fields[0].name, "github_token");
        assert!(methods[0].fields[0].secret);
        assert!(methods[0].description.contains("Copilot Requests"));
        assert!(methods[0].description.contains("Copilot Free"));
        assert_eq!(
            methods[0].help_url.as_deref(),
            Some("https://github.com/settings/personal-access-tokens/new")
        );
    }

    #[test]
    fn copilot_token_prefixes_accept_documented_forms_and_reject_classic() {
        // Fine-grained PAT, OAuth token, GitHub App user token.
        assert_eq!(copilot_token_prefix_failure("github_pat_abc"), None);
        assert_eq!(copilot_token_prefix_failure("gho_abc"), None);
        assert_eq!(copilot_token_prefix_failure("ghu_abc"), None);

        let classic = copilot_token_prefix_failure("ghp_abc").expect("classic token rejected");
        assert_eq!(classic, ProviderAuthFailure::UnsupportedToken);
        assert!(classic
            .user_message()
            .contains("Classic tokens are not supported"));
    }

    #[test]
    fn copilot_api_failure_classifies_status_and_bounded_body() {
        assert_eq!(
            copilot_api_failure(401, "Bad credentials"),
            ProviderAuthFailure::TokenRejected
        );
        assert_eq!(
            copilot_api_failure(
                403,
                r#"{"message":"The token is missing the Copilot Requests permission"}"#
            ),
            ProviderAuthFailure::MissingPermission
        );
        assert_eq!(
            copilot_api_failure(403, "Forbidden"),
            ProviderAuthFailure::NoAccess
        );
        assert_eq!(
            copilot_api_failure(404, "Not Found"),
            ProviderAuthFailure::Unavailable
        );
        assert_eq!(
            copilot_api_failure(429, "Too Many Requests"),
            ProviderAuthFailure::QuotaExceeded
        );
        assert_eq!(
            copilot_api_failure(500, "Server Error"),
            ProviderAuthFailure::Network
        );

        // The body is bounded: permission text past the limit is not inspected.
        let oversized = format!("{}permission", "x".repeat(4096));
        assert_eq!(
            copilot_api_failure(403, &oversized),
            ProviderAuthFailure::NoAccess
        );
    }

    #[test]
    fn copilot_seat_is_required_and_free_still_counts_as_a_seat() {
        assert_eq!(copilot_seat_failure(Some(true)), None);
        // Unknown is left to the models call; only an explicit false fails.
        assert_eq!(copilot_seat_failure(None), None);
        assert_eq!(
            copilot_seat_failure(Some(false)),
            Some(ProviderAuthFailure::NoSeat)
        );
    }

    #[test]
    fn copilot_failure_messages_never_contain_the_token() {
        let tokens = [
            "github_pat_secret",
            "gho_secret",
            "ghu_secret",
            "ghp_secret",
        ];
        let bodies = [
            "",
            "Bad credentials",
            r#"{"message":"permission denied"}"#,
            "quota exceeded",
            "Not Found",
        ];
        for token in tokens {
            for status in [401, 403, 404, 429, 500] {
                for body in bodies {
                    assert!(!copilot_api_failure(status, body)
                        .user_message()
                        .contains(token));
                    // Even when the provider echoes the token in its body, the
                    // classifier only returns static text.
                    let echoed = format!("{body} token={token}");
                    assert!(!copilot_api_failure(status, &echoed)
                        .user_message()
                        .contains(token));
                }
            }
            if let Some(failure) = copilot_token_prefix_failure(token) {
                assert!(!failure.user_message().contains(token));
            }
        }
    }

    #[test]
    fn copilot_model_filter_keeps_only_chat_routes() {
        let chat = CopilotModel {
            id: "gpt-4.1".to_string(),
            supported_endpoints: Some(vec!["/chat/completions".to_string()]),
        };
        let messages = CopilotModel {
            id: "claude-sonnet-4.6".to_string(),
            supported_endpoints: Some(vec!["/v1/messages".to_string()]),
        };
        assert!(copilot_model_is_chat(&chat));
        assert!(!copilot_model_is_chat(&messages));
    }
}
