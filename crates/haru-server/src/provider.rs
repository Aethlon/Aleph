//! Provider transport shared by the headless task loop and the orchestrator.
//!
//! Routing (which catalog model to use) comes from `haru-gateway`; this module
//! turns a routing decision into a concrete OpenAI-compatible request and
//! normalizes the reply into [`haru_runtime::Reply`].
//!
//! It also owns startup provider-configuration validation: at least one usable
//! provider (key + valid endpoint + known model) must exist before the server
//! accepts work, conflicting settings fail fast, and per-agent
//! provider/model overrides are resolved (and rejected when they name an
//! unconfigured provider) here. Error and log surfaces never carry key values,
//! `Authorization` headers, or prompt content: messages name the environment
//! variable to set, never its value. See `docs/PROVIDER_CONFIG.md`.

use std::fmt;
use std::time::Duration;

use haru_gateway::{Capability, ModelSpec, RouteRequest, TaskKind};
use haru_host::async_trait;
use haru_runtime::{cap, ChatMessage, FunctionCall, Provider, Reply, ToolCall};
use serde_json::{json, Value};

use crate::models::ModelRegistry;
use crate::Config;

pub(crate) struct ProviderTarget {
    pub endpoint: String,
    pub api_key: String,
    pub model: String,
    pub model_id: String,
    pub provider: String,
    pub input_cost_per_mtok: f64,
    pub output_cost_per_mtok: f64,
}

/// The key must never reach a log line through `{:?}` (target structs are
/// handy to log while debugging routing), so `Debug` redacts it.
impl fmt::Debug for ProviderTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderTarget")
            .field("endpoint", &self.endpoint)
            .field("api_key", &"[redacted]")
            .field("key_configured", &!self.api_key.trim().is_empty())
            .field("model", &self.model)
            .field("model_id", &self.model_id)
            .field("provider", &self.provider)
            .field("input_cost_per_mtok", &self.input_cost_per_mtok)
            .field("output_cost_per_mtok", &self.output_cost_per_mtok)
            .finish()
    }
}

/// Strip configured secrets (and any `Bearer …` / `token=…` fragment) from text
/// that is about to become an error return or a log line. Provider error
/// bodies can echo request details back, so they pass through here before
/// being capped into an error string.
pub(crate) fn redact_provider_error(text: &str, secrets: &[&str]) -> String {
    crate::production::redact_secrets(text, secrets)
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Resolve a model through the gateway, then find its key.
///
/// Every headless run executes tools, so tool calling is always required.
/// Writable runs additionally require the `coding` capability.
pub(crate) fn resolve(
    config: &Config,
    selector: Option<&str>,
    task: TaskKind,
    writable: bool,
) -> Result<ProviderTarget, String> {
    resolve_inner(config, selector, task, writable)
}

/// Optional per-agent provider/model override (agent-registry pass-through).
///
/// `None` fields mean "no opinion". A set `model` pins the agent to that
/// catalog id or wire model; a set `provider` pins it to a configured
/// provider (with `model` unset, the first catalog model of that provider is
/// used). An override naming a provider or model that is not configured is
/// rejected — see [`validate_override`]. Keys are never part of an override:
/// they stay in the environment / encrypted model store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProviderOverride {
    pub provider: Option<String>,
    pub model: Option<String>,
}

impl ProviderOverride {
    /// Normalize raw parts: trim, lowercase the provider, empty means unset.
    pub(crate) fn new(provider: Option<&str>, model: Option<&str>) -> Self {
        Self {
            provider: provider
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_ascii_lowercase()),
            model: model
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.provider.is_none() && self.model.is_none()
    }
}

/// Distinct configured provider names (lowercased, sorted) from the catalog.
pub(crate) fn configured_providers(config: &Config) -> Vec<String> {
    let mut providers: Vec<String> = config
        .models
        .list()
        .iter()
        .map(|info| info.provider.trim().to_ascii_lowercase())
        .filter(|provider| !provider.is_empty())
        .collect();
    providers.sort();
    providers.dedup();
    providers
}

/// Reject an override that names an unconfigured provider or model, or whose
/// provider/model pair disagree. Messages name configured providers/models
/// (configuration, not secrets) and never contain a key value.
pub(crate) fn validate_override(
    config: &Config,
    provider_override: &ProviderOverride,
) -> Result<(), String> {
    if let Some(provider) = provider_override.provider.as_deref() {
        let configured = configured_providers(config);
        if !configured.iter().any(|candidate| candidate == provider) {
            return Err(format!(
                "provider '{provider}' is not configured; configured providers: {}",
                if configured.is_empty() {
                    "(none)".to_string()
                } else {
                    configured.join(", ")
                }
            ));
        }
    }
    if let Some(model) = provider_override.model.as_deref() {
        let infos = config.models.list();
        let Some(info) = infos
            .iter()
            .find(|info| info.id == model || info.model == model)
        else {
            let mut ids: Vec<&str> = infos.iter().map(|info| info.id.as_str()).collect();
            ids.sort();
            let listed = if ids.len() > 10 {
                format!("{}, … ({} models)", ids[..10].join(", "), ids.len())
            } else {
                ids.join(", ")
            };
            return Err(format!(
                "model '{model}' is not in the configured catalog; configured models: {}",
                if listed.is_empty() {
                    "(none)".to_string()
                } else {
                    listed
                }
            ));
        };
        if let Some(provider) = provider_override.provider.as_deref() {
            if !info.provider.trim().eq_ignore_ascii_case(provider) {
                return Err(format!(
                    "provider '{provider}' does not match model '{}' (provider '{}')",
                    info.id, info.provider
                ));
            }
        }
    }
    Ok(())
}

/// Resolve with an optional per-agent override layered over the usual
/// selector. Precedence: override `model` > override `provider` (first
/// catalog model of that provider) > explicit request selector > gateway
/// tier routing. The override is validated first, so an unconfigured
/// provider/model fails before any routing or key lookup.
pub(crate) fn resolve_with_override(
    config: &Config,
    provider_override: Option<&ProviderOverride>,
    selector: Option<&str>,
    task: TaskKind,
    writable: bool,
) -> Result<ProviderTarget, String> {
    let override_ref = provider_override.filter(|candidate| !candidate.is_empty());
    let secrets: Vec<&str> = vec![config.api_key.as_str()];
    if let Some(provider_override) = override_ref {
        validate_override(config, provider_override)
            .map_err(|error| redact_provider_error(&error, &secrets))?;
    }

    let mut effective_selector: Option<String> = None;
    if let Some(provider_override) = override_ref {
        if let Some(model) = provider_override.model.as_deref() {
            effective_selector = Some(model.to_string());
        } else if let Some(provider) = provider_override.provider.as_deref() {
            // `validate_override` proved a model of this provider exists.
            effective_selector = config
                .models
                .list()
                .iter()
                .find(|info| info.provider.trim().eq_ignore_ascii_case(provider))
                .map(|info| info.id.clone());
        }
    }
    let target = resolve_inner(
        config,
        effective_selector.as_deref().or(selector),
        task,
        writable,
    )
    .map_err(|error| redact_provider_error(&error, &secrets))?;

    if let Some(provider) = override_ref.and_then(|candidate| candidate.provider.as_deref()) {
        if !target.provider.trim().eq_ignore_ascii_case(provider) {
            return Err(redact_provider_error(
                &format!(
                    "provider '{provider}' is not configured for model '{}'; \
                     configured providers: {}",
                    target.model_id,
                    configured_providers(config).join(", ")
                ),
                &secrets,
            ));
        }
    }
    Ok(target)
}

fn resolve_inner(
    config: &Config,
    selector: Option<&str>,
    task: TaskKind,
    writable: bool,
) -> Result<ProviderTarget, String> {
    let mut route_request = match selector.map(str::trim).filter(|value| !value.is_empty()) {
        Some(selector) => RouteRequest::new(task).with_selector(selector),
        None => RouteRequest::new(task),
    };
    route_request.required_capabilities = vec![Capability::Chat, Capability::Tools];
    if writable {
        route_request.required_capabilities.push(Capability::Coding);
    }
    let decision = config
        .models
        .route(&route_request)
        .map_err(|error| format!("model routing: {error}"))?;
    let api_key = config
        .models
        .key_for(&decision.model)
        .or_else(|| {
            let fallback = config.api_key.trim();
            if fallback.is_empty() {
                None
            } else {
                Some(fallback.to_string())
            }
        })
        .ok_or_else(|| {
            format!(
                "no API key for model '{}': set {} or HARU_PROVIDER_KEY",
                decision.model.id,
                decision
                    .model
                    .api_key_env
                    .as_deref()
                    .unwrap_or("HARU_PROVIDER_KEY")
            )
        })?;
    Ok(ProviderTarget {
        endpoint: decision.model.endpoint,
        api_key,
        model: decision.model.model,
        model_id: decision.model.id,
        provider: decision.model.provider,
        input_cost_per_mtok: decision.model.input_cost_per_mtok,
        output_cost_per_mtok: decision.model.output_cost_per_mtok,
    })
}

// ---------------------------------------------------------------------------
// Startup validation.
// ---------------------------------------------------------------------------

/// Validate an endpoint base URL and return its normalized form (trimmed, no
/// trailing `/`). The transport appends `/chat/completions`, so the value
/// must be a base URL: http(s) scheme, a real host, no credentials, query, or
/// fragment (keys travel in headers from the environment, never in the URL),
/// and no `/chat/completions` suffix. Error messages never echo the rejected
/// value, which may itself contain a credential.
pub(crate) fn validate_endpoint_url(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err("endpoint must be non-empty".to_string());
    }
    if value
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err("endpoint must not contain whitespace".to_string());
    }
    let lower = value.to_ascii_lowercase();
    let (scheme, rest) = if let Some(rest) = lower.strip_prefix("https://") {
        ("https", &value[value.len() - rest.len()..])
    } else if let Some(rest) = lower.strip_prefix("http://") {
        ("http", &value[value.len() - rest.len()..])
    } else {
        return Err("endpoint must start with http:// or https://".to_string());
    };
    if rest.contains('#') {
        return Err("endpoint must not contain a fragment".to_string());
    }
    if rest.contains('?') {
        return Err(
            "endpoint must not contain a query string; keys belong in environment variables, not the URL"
                .to_string(),
        );
    }
    let authority = match rest.find('/') {
        Some(index) => &rest[..index],
        None => rest,
    };
    if authority.contains('@') {
        return Err("endpoint must not contain credentials".to_string());
    }
    if authority.is_empty() {
        return Err("endpoint host must be non-empty".to_string());
    }
    validate_authority(authority)?;
    let normalized = format!("{scheme}://{rest}")
        .trim_end_matches('/')
        .to_string();
    if normalized
        .to_ascii_lowercase()
        .ends_with("/chat/completions")
    {
        return Err(
            "endpoint must be the base URL without /chat/completions; the server appends it"
                .to_string(),
        );
    }
    Ok(normalized)
}

fn validate_authority(authority: &str) -> Result<(), String> {
    if let Some(stripped) = authority.strip_prefix('[') {
        let Some(end) = stripped.find(']') else {
            return Err("endpoint IPv6 host is malformed".to_string());
        };
        if end == 0 {
            return Err("endpoint host must be non-empty".to_string());
        }
        let tail = &stripped[end + 1..];
        if tail.is_empty() {
            return Ok(());
        }
        return match tail.strip_prefix(':') {
            Some(port) => validate_port(port),
            None => Err("endpoint host is malformed".to_string()),
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => {
            if host.is_empty() {
                return Err("endpoint host must be non-empty".to_string());
            }
            if host.contains(':') {
                return Err("endpoint host is malformed".to_string());
            }
            validate_port(port)
        }
        None => Ok(()),
    }
}

fn validate_port(raw: &str) -> Result<(), String> {
    let port: u16 = raw
        .parse()
        .map_err(|_| "endpoint port must be an integer 1-65535".to_string())?;
    if port == 0 {
        return Err("endpoint port must not be 0".to_string());
    }
    Ok(())
}

/// Outcome of a successful startup check. Contains only configuration names —
/// never key values — so it is safe to log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProviderSummary {
    pub default_model_id: String,
    pub default_provider: String,
    /// Providers with at least one usable model (valid endpoint + key).
    pub configured_providers: Vec<String>,
    pub usable_models: usize,
}

/// Pure startup validation over an explicit model list. `is_key_configured`
/// answers "does this model already have a usable key" (environment variable
/// present, runtime-registered, or encrypted-store key); when it is false for
/// every model, `fallback_key_present` (the `HARU_PROVIDER_KEY` /
/// `OPENAI_API_KEY` fallback `resolve` uses) can still make a model usable.
/// `explicit_model` is an operator-set model (`HARU_PROVIDER_MODEL` or a
/// profile default) and must name a configured model.
pub(crate) fn validate_models(
    models: &[ModelSpec],
    default_id: Option<&str>,
    is_key_configured: &dyn Fn(&ModelSpec) -> bool,
    fallback_key_present: bool,
    explicit_model: Option<&str>,
) -> Result<ProviderSummary, String> {
    if models.is_empty() {
        return Err(
            "no provider models configured: set HARU_MODEL_CATALOG_JSON, or \
             HARU_PROVIDER_KEY with HARU_PROVIDER_MODEL/HARU_PROVIDER_ENDPOINT"
                .to_string(),
        );
    }
    let mut seen_ids: Vec<&str> = Vec::new();
    for model in models {
        let id = model.id.trim();
        if id.is_empty() || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("model id must be non-empty and contain no whitespace".to_string());
        }
        if seen_ids.contains(&id) {
            return Err(format!(
                "duplicate model id '{id}' in provider configuration"
            ));
        }
        seen_ids.push(id);
        let wire = model.model.trim();
        if wire.is_empty() || wire.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!(
                "model '{id}' wire model must be non-empty and contain no whitespace"
            ));
        }
        if model.provider.trim().is_empty() {
            return Err(format!("model '{id}' provider must be non-empty"));
        }
        if let Err(error) = validate_endpoint_url(&model.endpoint) {
            return Err(format!("model '{id}' endpoint: {error}"));
        }
    }

    if let Some(explicit) = explicit_model.map(str::trim).filter(|v| !v.is_empty()) {
        if !models
            .iter()
            .any(|model| model.id == explicit || model.model == explicit)
        {
            let mut ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
            ids.sort();
            return Err(format!(
                "HARU_PROVIDER_MODEL names model '{explicit}' which is not in the \
                 configured catalog; configured models: {}",
                if ids.len() > 10 {
                    format!("{}, … ({} models)", ids[..10].join(", "), ids.len())
                } else {
                    ids.join(", ")
                }
            ));
        }
    }

    let usable: Vec<&ModelSpec> = models
        .iter()
        .filter(|model| fallback_key_present || is_key_configured(model))
        .collect();
    if usable.is_empty() {
        let mut key_vars: Vec<&str> = models
            .iter()
            .filter_map(|model| model.api_key_env.as_deref())
            .collect();
        key_vars.sort();
        key_vars.dedup();
        let hint = if key_vars.is_empty() {
            "HARU_PROVIDER_KEY".to_string()
        } else {
            key_vars.join(" or ")
        };
        return Err(format!(
            "no usable provider: no API key is configured for any model; \
             set {hint} (or HARU_PROVIDER_KEY / OPENAI_API_KEY as a fallback)"
        ));
    }

    let default = default_id
        .and_then(|id| models.iter().find(|model| model.id == id))
        .or_else(|| usable.first().copied())
        .unwrap_or(&models[0]);
    let mut providers: Vec<String> = usable
        .iter()
        .map(|model| model.provider.trim().to_ascii_lowercase())
        .collect();
    providers.sort();
    providers.dedup();
    Ok(ProviderSummary {
        default_model_id: default.id.clone(),
        default_provider: default.provider.clone(),
        configured_providers: providers,
        usable_models: usable.len(),
    })
}

/// Validate the live registry (base catalog + runtime models) at startup.
/// Key presence goes through the registry, so environment-named, in-memory,
/// and encrypted-store keys all count; `fallback_key_present` covers the
/// global `HARU_PROVIDER_KEY` / `OPENAI_API_KEY` fallback.
pub(crate) fn validate_startup(
    registry: &ModelRegistry,
    fallback_key_present: bool,
    explicit_model: Option<&str>,
) -> Result<ProviderSummary, String> {
    let mut specs = Vec::new();
    for info in registry.list() {
        let request = RouteRequest::new(TaskKind::General).with_selector(info.id.clone());
        let decision = registry
            .route(&request)
            .map_err(|error| format!("configured model '{}': {error}", info.id))?;
        specs.push(decision.model);
    }
    let default_id = registry.default_model().map(|model| model.id);
    validate_models(
        &specs,
        default_id.as_deref(),
        &|model| registry.key_for(model).is_some(),
        fallback_key_present,
        explicit_model,
    )
}

/// Snapshot of the provider-related environment, read once. Values here are
/// configuration (model/provider/endpoint names and the catalog JSON), never
/// key values: key presence is probed by [`non_empty_env`] at validation
/// time, so this struct is safe to debug-log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProviderEnv {
    /// `HARU_MODEL_CATALOG_JSON`
    pub catalog_json: Option<String>,
    /// `HARU_PROVIDER`
    pub provider: Option<String>,
    /// `HARU_PROVIDER_ENDPOINT`
    pub endpoint: Option<String>,
    /// `HARU_PROVIDER_MODEL`
    pub model: Option<String>,
    /// `HARU_MODEL_ID`
    pub model_id: Option<String>,
    /// `HARU_MODEL_TIER`
    pub model_tier: Option<String>,
}

impl ProviderEnv {
    pub(crate) fn from_env() -> Self {
        Self {
            catalog_json: non_empty_env("HARU_MODEL_CATALOG_JSON"),
            provider: non_empty_env("HARU_PROVIDER"),
            endpoint: non_empty_env("HARU_PROVIDER_ENDPOINT"),
            model: non_empty_env("HARU_PROVIDER_MODEL"),
            model_id: non_empty_env("HARU_MODEL_ID"),
            model_tier: non_empty_env("HARU_MODEL_TIER"),
        }
    }

    /// Cross-check the legacy single-provider variables against the catalog
    /// the gateway actually built. When `HARU_MODEL_CATALOG_JSON` is set it
    /// is authoritative: a legacy variable that disagrees with it (endpoint,
    /// provider, or a model the catalog does not contain) is a conflicting
    /// setting and fails fast instead of being silently ignored. The tier
    /// name is validated on the legacy path, where the gateway would
    /// otherwise silently fall back to `fast`.
    pub(crate) fn validate_against(
        &self,
        catalog: &haru_gateway::ModelCatalog,
    ) -> Result<(), String> {
        const KNOWN_TIERS: [&str; 7] = [
            "smart", "coding", "security", "design", "ops", "search", "fast",
        ];
        if self.catalog_json.is_none() {
            if let Some(tier) = self.model_tier.as_deref() {
                if !KNOWN_TIERS.contains(&tier.trim().to_ascii_lowercase().as_str()) {
                    return Err(format!(
                        "HARU_MODEL_TIER names unknown tier '{tier}'; expected one of: {}",
                        KNOWN_TIERS.join(", ")
                    ));
                }
            }
        }
        if let Some(endpoint) = self.endpoint.as_deref() {
            let normalized = validate_endpoint_url(endpoint)
                .map_err(|error| format!("HARU_PROVIDER_ENDPOINT: {error}"))?;
            if self.catalog_json.is_some() {
                if let Some(default) = catalog.default_model() {
                    let catalog_endpoint = default.endpoint.trim().trim_end_matches('/');
                    if normalized != catalog_endpoint {
                        return Err(
                            "HARU_PROVIDER_ENDPOINT conflicts with HARU_MODEL_CATALOG_JSON: \
                             the catalog is authoritative, so the legacy endpoint would be \
                             ignored; remove HARU_PROVIDER_ENDPOINT or put the endpoint in \
                             the catalog entry"
                                .to_string(),
                        );
                    }
                }
            }
        }
        if self.catalog_json.is_some() {
            if let (Some(provider), Some(default)) = (
                self.provider
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty()),
                catalog.default_model(),
            ) {
                if !provider.eq_ignore_ascii_case(default.provider.trim()) {
                    return Err(format!(
                        "HARU_PROVIDER names provider '{provider}' which conflicts with \
                         HARU_MODEL_CATALOG_JSON default model '{}' (provider '{}')",
                        default.id, default.provider
                    ));
                }
            }
            if let Some(model_id) = self.model_id.as_deref() {
                if !catalog.models.iter().any(|model| model.id == model_id) {
                    return Err(format!(
                        "HARU_MODEL_ID names model '{model_id}' which is not in \
                         HARU_MODEL_CATALOG_JSON; the catalog is authoritative"
                    ));
                }
            }
        }
        if let Some(model) = self.model.as_deref() {
            if !catalog
                .models
                .iter()
                .any(|candidate| candidate.id == model || candidate.model == model)
            {
                let mut ids: Vec<&str> = catalog
                    .models
                    .iter()
                    .map(|model| model.id.as_str())
                    .collect();
                ids.sort();
                return Err(format!(
                    "HARU_PROVIDER_MODEL names model '{model}' which is not in the \
                     configured catalog; configured models: {}",
                    if ids.len() > 10 {
                        format!("{}, … ({} models)", ids[..10].join(", "), ids.len())
                    } else {
                        ids.join(", ")
                    }
                ));
            }
        }
        Ok(())
    }
}

/// OpenAI-compatible chat completions. Provider dialects that differ are the
/// gateway's concern; the runtime speaks one normalized shape.
pub(crate) struct OpenAiProvider {
    client: reqwest::Client,
    endpoint: String,
    api_key: String,
    model: String,
}

impl OpenAiProvider {
    pub(crate) fn new(target: &ProviderTarget) -> Result<Self, String> {
        let endpoint = validate_endpoint_url(&target.endpoint)
            .map_err(|error| format!("provider endpoint: {error}"))?;
        if target.model.trim().is_empty() {
            return Err("provider model must be non-empty".to_string());
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|error| {
                format!(
                    "http client: {}",
                    redact_provider_error(&error.to_string(), &[&target.api_key])
                )
            })?;
        Ok(Self {
            client,
            endpoint,
            api_key: target.api_key.clone(),
            model: target.model.clone(),
        })
    }
}

fn parse_openai_reply(value: &Value, raw_for_error: &str) -> Result<Reply, String> {
    let message = value
        .pointer("/choices/0/message")
        .ok_or_else(|| format!("provider reply has no message: {}", cap(raw_for_error, 400)))?;
    let content = message
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut tool_calls = Vec::new();
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (index, call) in calls.iter().enumerate() {
            let name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let arguments = match call.pointer("/function/arguments") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
                None => "{}".to_string(),
            };
            tool_calls.push(ToolCall {
                id: call
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_{index}")),
                kind: "function".to_string(),
                function: FunctionCall { name, arguments },
            });
        }
    }
    // Legacy singular function_call.
    if tool_calls.is_empty() {
        if let Some(call) = message.get("function_call") {
            if let Some(name) = call.get("name").and_then(Value::as_str) {
                let arguments = match call.get("arguments") {
                    Some(Value::String(text)) => text.clone(),
                    Some(other) => other.to_string(),
                    None => "{}".to_string(),
                };
                tool_calls.push(ToolCall {
                    id: "call_legacy".to_string(),
                    kind: "function".to_string(),
                    function: FunctionCall {
                        name: name.to_string(),
                        arguments,
                    },
                });
            }
        }
    }
    Ok(Reply {
        content,
        tool_calls,
    })
}

#[async_trait]
impl Provider for OpenAiProvider {
    async fn complete(&self, messages: &[ChatMessage], tools: &[Value]) -> Result<Reply, String> {
        let url = format!("{}/chat/completions", self.endpoint.trim_end_matches('/'));
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "max_tokens": 4096,
            "stream": false,
        });
        // Sampling temperature is provider-specific (SubQ Savant only accepts 1; some reasoning
        // models reject it entirely). Default 0.2 for coding determinism; override with
        // HARU_PROVIDER_TEMPERATURE=<number>, or set it to "omit" to leave the field out.
        match std::env::var("HARU_PROVIDER_TEMPERATURE") {
            Ok(raw) if raw.trim().is_empty() || raw.trim().eq_ignore_ascii_case("omit") => {}
            Ok(raw) => {
                if let Ok(value) = raw.trim().parse::<f64>() {
                    body["temperature"] = json!(value);
                } else {
                    body["temperature"] = json!(0.2);
                }
            }
            Err(_) => {
                body["temperature"] = json!(0.2);
            }
        }
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools.to_vec());
            body["tool_choice"] = json!("auto");
        }
        let secrets: [&str; 1] = [&self.api_key];
        let mut last_error: Option<String> = None;
        // Providers occasionally return a truncated or malformed success body
        // (especially with long shell/tool arguments). Retry the same request a
        // bounded number of times before surfacing the parse failure.
        for attempt in 0..3 {
            let response = self
                .client
                .post(&url)
                .bearer_auth(&self.api_key)
                .json(&body)
                .send()
                .await
                .map_err(|error| {
                    redact_provider_error(&format!("provider request: {error}"), &secrets)
                })?;
            let status = response.status();
            let raw = response.text().await.map_err(|error| {
                redact_provider_error(&format!("provider body: {error}"), &secrets)
            })?;
            if !status.is_success() {
                // Redact before capping so a cap cannot split a secret prefix
                // into the error message.
                let redacted = redact_provider_error(&raw, &secrets);
                return Err(format!("provider {status}: {}", cap(&redacted, 800)));
            }
            // Parse the raw body before any redaction. Redaction is for error
            // surfaces only and must never rewrite a successful JSON payload
            // (a tool command can legitimately contain `token=`/`Bearer`).
            match serde_json::from_str::<Value>(&raw) {
                Ok(value) => {
                    let redacted = redact_provider_error(&raw, &secrets);
                    return parse_openai_reply(&value, &redacted);
                }
                Err(error) => {
                    let redacted = redact_provider_error(&raw, &secrets);
                    last_error = Some(format!(
                        "provider JSON (attempt {}/3): {error}: {}",
                        attempt + 1,
                        cap(&redacted, 400)
                    ));
                }
            }
        }
        Err(last_error.unwrap_or_else(|| "provider returned an invalid reply".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haru_gateway::{Capability, ModelCatalog, ModelTier};
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn spec(
        id: &str,
        provider: &str,
        model: &str,
        endpoint: &str,
        key_env: Option<&str>,
    ) -> ModelSpec {
        ModelSpec {
            id: id.to_string(),
            provider: provider.to_string(),
            model: model.to_string(),
            endpoint: endpoint.to_string(),
            api_key_env: key_env.map(str::to_string),
            tier: ModelTier::Fast,
            capabilities: vec![Capability::Chat, Capability::Tools, Capability::Coding],
            context_window: 128_000,
            input_cost_per_mtok: 0.0,
            output_cost_per_mtok: 0.0,
        }
    }

    fn key_closure(present: &[&str]) -> impl Fn(&ModelSpec) -> bool {
        let present: HashSet<String> = present.iter().map(|v| (*v).to_string()).collect();
        move |model: &ModelSpec| {
            model
                .api_key_env
                .as_deref()
                .is_some_and(|name| present.contains(name))
        }
    }

    fn test_config(catalog: ModelCatalog, fallback_key: &str) -> (Arc<Config>, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("haru-provider-test-{}", uuid::Uuid::new_v4()));
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let prod = crate::production::ProdSettings::standalone_default();
        let timeout = prod.provider_timeout_secs;
        let config = Config {
            token: "test-token-at-least-16-chars".to_string(),
            admin_token: None,
            api_key: fallback_key.to_string(),
            model: "unused".to_string(),
            models: Arc::new(ModelRegistry::new(catalog, &data_dir)),
            profile: Arc::new(crate::profile::ProfileStore::new(&data_dir)),
            data_dir: data_dir.clone(),
            out_dir: root.join("out"),
            prod,
            http_client: crate::production::http_client(timeout),
        };
        (Arc::new(config), root)
    }

    fn two_provider_catalog() -> ModelCatalog {
        ModelCatalog {
            default_id: Some("openai-main".to_string()),
            models: vec![
                spec(
                    "openai-main",
                    "openai",
                    "gpt-4o-mini",
                    "https://api.openai.com/v1",
                    Some("OPENAI_API_KEY"),
                ),
                spec(
                    "anthropic-main",
                    "anthropic",
                    "claude-sonnet-5",
                    "https://api.anthropic.com/v1",
                    Some("ANTHROPIC_API_KEY"),
                ),
            ],
        }
    }

    #[test]
    fn missing_provider_key_fails_and_names_the_variable() {
        let models = two_provider_catalog().models;
        let error = validate_models(&models, Some("openai-main"), &key_closure(&[]), false, None)
            .unwrap_err();
        assert!(error.contains("no usable provider"), "{error}");
        // Names the variables to set, never a value.
        assert!(error.contains("ANTHROPIC_API_KEY"), "{error}");
        assert!(error.contains("OPENAI_API_KEY"), "{error}");
        assert!(error.contains("HARU_PROVIDER_KEY"), "{error}");
    }

    #[test]
    fn one_valid_provider_passes() {
        let models = two_provider_catalog().models;
        let summary = validate_models(
            &models,
            Some("openai-main"),
            &key_closure(&["ANTHROPIC_API_KEY"]),
            false,
            None,
        )
        .expect("one keyed provider is usable");
        assert_eq!(summary.usable_models, 1);
        assert_eq!(summary.configured_providers, vec!["anthropic".to_string()]);
        assert_eq!(summary.default_model_id, "openai-main");

        // The global fallback key also makes a model usable.
        let summary = validate_models(&models, None, &key_closure(&[]), true, None)
            .expect("fallback key is usable");
        assert_eq!(summary.usable_models, 2);
    }

    #[test]
    fn invalid_urls_are_rejected_without_echoing_secrets() {
        for endpoint in [
            "api.openai.com/v1",
            "ftp://example.test/v1",
            "https://user:hunter2-secret@example.test/v1",
            "https://example.test/v1?api_key=hunter2-secret",
            "https://example.test/v1#frag",
            "https://example.test:99999/v1",
            "https://example.test/v1/chat/completions",
            "https://exa mple.test/v1",
            "",
        ] {
            let error = validate_endpoint_url(endpoint).unwrap_err();
            assert!(
                !error.contains("hunter2-secret"),
                "endpoint error echoed a credential: {error}"
            );
            if !endpoint.is_empty() {
                assert!(
                    !error.contains(endpoint),
                    "endpoint error echoed the rejected value: {error}"
                );
            }
        }
        // In a catalog the failure names the model.
        let models = vec![spec(
            "bad",
            "openai",
            "gpt-4o-mini",
            "https://user:pw@example.test/v1",
            Some("OPENAI_API_KEY"),
        )];
        let error = validate_models(
            &models,
            None,
            &key_closure(&["OPENAI_API_KEY"]),
            false,
            None,
        )
        .unwrap_err();
        assert!(error.contains("'bad'"), "{error}");
        assert!(!error.contains("pw@"), "{error}");
    }

    #[test]
    fn valid_endpoints_normalize() {
        assert_eq!(
            validate_endpoint_url("https://api.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            validate_endpoint_url("http://127.0.0.1:4318/v1").unwrap(),
            "http://127.0.0.1:4318/v1"
        );
        assert_eq!(
            validate_endpoint_url("https://opencode.ai/zen/go/v1").unwrap(),
            "https://opencode.ai/zen/go/v1"
        );
        assert_eq!(
            validate_endpoint_url("https://generativelanguage.googleapis.com/v1beta/openai")
                .unwrap(),
            "https://generativelanguage.googleapis.com/v1beta/openai"
        );
    }

    #[test]
    fn unknown_explicit_model_and_conflicting_env_are_rejected() {
        let models = two_provider_catalog().models;
        let error = validate_models(
            &models,
            None,
            &key_closure(&["OPENAI_API_KEY"]),
            false,
            Some("no-such-model"),
        )
        .unwrap_err();
        assert!(error.contains("HARU_PROVIDER_MODEL"), "{error}");
        assert!(error.contains("no-such-model"), "{error}");

        let catalog = two_provider_catalog();
        // Legacy endpoint disagreeing with the authoritative catalog.
        let env = ProviderEnv {
            catalog_json: Some("{}".to_string()),
            endpoint: Some("https://api.deepseek.com".to_string()),
            ..Default::default()
        };
        let error = env.validate_against(&catalog).unwrap_err();
        assert!(error.contains("HARU_PROVIDER_ENDPOINT"), "{error}");
        assert!(error.contains("HARU_MODEL_CATALOG_JSON"), "{error}");

        // Legacy provider disagreeing with the catalog default.
        let env = ProviderEnv {
            catalog_json: Some("{}".to_string()),
            provider: Some("deepseek".to_string()),
            ..Default::default()
        };
        let error = env.validate_against(&catalog).unwrap_err();
        assert!(error.contains("HARU_PROVIDER"), "{error}");

        // Unknown tier on the legacy path.
        let env = ProviderEnv {
            model_tier: Some("enormous".to_string()),
            ..Default::default()
        };
        let error = env.validate_against(&catalog).unwrap_err();
        assert!(error.contains("HARU_MODEL_TIER"), "{error}");

        // Agreeing settings pass.
        let env = ProviderEnv {
            catalog_json: Some("{}".to_string()),
            provider: Some("OpenAI".to_string()),
            endpoint: Some("https://api.openai.com/v1/".to_string()),
            model: Some("gpt-4o-mini".to_string()),
            ..Default::default()
        };
        env.validate_against(&catalog).expect("agreeing env");
    }

    #[test]
    fn empty_whitespace_and_duplicate_models_are_rejected() {
        let cases: Vec<Vec<ModelSpec>> = vec![
            vec![spec("", "openai", "m", "https://api.openai.com/v1", None)],
            vec![spec("a", "openai", " ", "https://api.openai.com/v1", None)],
            vec![spec("a", "", "m", "https://api.openai.com/v1", None)],
            vec![
                spec("a", "openai", "m", "https://api.openai.com/v1", None),
                spec("a", "openai", "m2", "https://api.openai.com/v1", None),
            ],
        ];
        for models in cases {
            assert!(validate_models(&models, None, &key_closure(&[]), true, None).is_err());
        }
        assert!(validate_models(&[], None, &key_closure(&[]), true, None).is_err());
    }

    #[test]
    fn per_agent_override_resolution() {
        // Keys come from the fallback here (env is not mutated in tests);
        // routing decisions do not need a live endpoint.
        let (config, root) = test_config(two_provider_catalog(), "sk-fallback-test");

        // Provider-only override pins to that provider's model.
        let anthropic = ProviderOverride::new(Some("Anthropic"), None);
        let target =
            resolve_with_override(&config, Some(&anthropic), None, TaskKind::General, false)
                .expect("anthropic override resolves");
        assert_eq!(target.provider, "anthropic");
        assert_eq!(target.model_id, "anthropic-main");
        assert_eq!(target.endpoint, "https://api.anthropic.com/v1");

        // Model override pins exactly.
        let by_model = ProviderOverride::new(None, Some("gpt-4o-mini"));
        let target =
            resolve_with_override(&config, Some(&by_model), None, TaskKind::General, false)
                .expect("model override resolves");
        assert_eq!(target.model_id, "openai-main");

        // Unconfigured provider is rejected, naming configured providers.
        let bogus = ProviderOverride::new(Some("cohere"), None);
        let error = resolve_with_override(&config, Some(&bogus), None, TaskKind::General, false)
            .unwrap_err();
        assert!(error.contains("cohere"), "{error}");
        assert!(error.contains("anthropic"), "{error}");
        assert!(!error.contains("sk-fallback-test"), "{error}");

        // Unknown model in an override is rejected too.
        let bogus_model = ProviderOverride::new(None, Some("no-such-model"));
        let error =
            resolve_with_override(&config, Some(&bogus_model), None, TaskKind::General, false)
                .unwrap_err();
        assert!(error.contains("no-such-model"), "{error}");

        // Provider/model mismatch is rejected.
        let mismatch = ProviderOverride::new(Some("openai"), Some("claude-sonnet-5"));
        assert!(
            resolve_with_override(&config, Some(&mismatch), None, TaskKind::General, false,)
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn redaction_covers_targets_and_error_text() {
        let target = ProviderTarget {
            endpoint: "https://api.openai.com/v1".to_string(),
            api_key: "sk-live-secret-1234".to_string(),
            model: "gpt-4o-mini".to_string(),
            model_id: "openai-main".to_string(),
            provider: "openai".to_string(),
            input_cost_per_mtok: 0.0,
            output_cost_per_mtok: 0.0,
        };
        let debug = format!("{target:?}");
        assert!(!debug.contains("sk-live-secret-1234"), "{debug}");
        assert!(debug.contains("[redacted]"), "{debug}");

        let text = "401 for Bearer sk-live-secret-1234 at https://x.test/?token=sk-live-secret-1234 key sk-live-secret-1234";
        let out = redact_provider_error(text, &[&target.api_key]);
        assert!(!out.contains("sk-live-secret-1234"), "{out}");
        assert!(out.contains("[redacted]"), "{out}");

        // The transport refuses a non-URL endpoint instead of posting to it.
        let mut bad = ProviderTarget {
            endpoint: "https://api.openai.com/v1".to_string(),
            api_key: "sk-live-secret-1234".to_string(),
            model: "gpt-4o-mini".to_string(),
            model_id: "openai-main".to_string(),
            provider: "openai".to_string(),
            input_cost_per_mtok: 0.0,
            output_cost_per_mtok: 0.0,
        };
        bad.endpoint = "file:///etc/passwd".to_string();
        let error = match OpenAiProvider::new(&bad) {
            Ok(_) => panic!("bad endpoint accepted"),
            Err(error) => error,
        };
        assert!(error.contains("http://"), "{error}");
        assert!(!error.contains("sk-live-secret-1234"), "{error}");
    }

    #[test]
    fn registry_startup_validation_uses_registered_keys() {
        // A deliberately obscure env var name: the ambient test environment
        // must not already provide a key for this model.
        let catalog = ModelCatalog {
            default_id: Some("anthropic-main".to_string()),
            models: vec![spec(
                "anthropic-main",
                "anthropic",
                "claude-sonnet-5",
                "https://api.anthropic.com/v1",
                Some("HARU_PROVIDER_TEST_KEY_DOES_NOT_EXIST"),
            )],
        };
        let (config, root) = test_config(catalog, "");
        // No env key and no fallback: fail fast, naming the variable.
        let error = validate_startup(&config.models, false, None).unwrap_err();
        assert!(error.contains("no usable provider"), "{error}");
        assert!(
            error.contains("HARU_PROVIDER_TEST_KEY_DOES_NOT_EXIST"),
            "{error}"
        );

        // Registering a key in-process makes the startup check pass without
        // any environment key.
        let register = crate::models::RegisterModel {
            spec: spec(
                "anthropic-main",
                "anthropic",
                "claude-sonnet-5",
                "https://api.anthropic.com/v1",
                Some("HARU_PROVIDER_TEST_KEY_DOES_NOT_EXIST"),
            ),
            api_key: Some("sk-ant-test-1234".to_string()),
        };
        config
            .models
            .upsert(register)
            .expect("register keyed model");
        let summary = validate_startup(&config.models, false, None).expect("keyed model usable");
        assert_eq!(summary.usable_models, 1);
        assert_eq!(summary.configured_providers, vec!["anthropic".to_string()]);
        assert!(!format!("{summary:?}").contains("sk-ant-test-1234"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn openai_provider_retries_truncated_json_and_parses_before_redaction() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 16384];
                let _ = socket.read(&mut buf).await;
                let body = if attempt == 0 {
                    r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"call_1","type":"function","function":{"name":"run_command","arguments":"{\"command\":\"echo partial"#
                } else {
                    r#"{"choices":[{"message":{"role":"assistant","content":"","tool_calls":[{"id":"call_2","type":"function","function":{"name":"run_command","arguments":"{\"command\":\"echo token=abc Bearer xyz\"}"}}]}}]}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        let target = ProviderTarget {
            endpoint: format!("http://{addr}"),
            api_key: "sk-test-key".to_string(),
            model: "test-model".to_string(),
            model_id: "test".to_string(),
            provider: "openai".to_string(),
            input_cost_per_mtok: 0.0,
            output_cost_per_mtok: 0.0,
        };
        let provider = OpenAiProvider::new(&target).expect("provider");
        let reply = provider.complete(&[], &[]).await.expect("retry succeeds");
        server.await.unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].function.name, "run_command");
        assert!(reply.tool_calls[0].function.arguments.contains("token=abc"));
        assert!(reply.tool_calls[0]
            .function
            .arguments
            .contains("Bearer xyz"));
    }
}
