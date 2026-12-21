//! Provider model discovery and offline preset catalog.
//!
//! `fetch_models` probes a live provider endpoint (`/models` variants) and
//! returns typed `ProviderModel` rows; OpenCode uses its official inference
//! documents (`opencode_catalog`). Any failure returns `Err`. The bundled
//! `presets()` catalog is a cold-start fallback for provider setup, never a
//! substitute for an entitlement-checked OpenCode list. `thinking_to_params`
//! lives here too: it translates the app's generic thinking mode/level pair
//! into each provider's native reasoning request-body parameters.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

lazy_static! {
    /// Official OpenCode model lists, cached per provider. Go and Zen never
    /// share an entry.
    static ref OPENCODE_CATALOG: Mutex<OpencodeCatalogCache> =
        Mutex::new(OpencodeCatalogCache::default());
    static ref DISCOVERED_MODELS: Mutex<HashMap<(String, String, String), (Instant, Vec<ProviderModel>)>> =
        Mutex::new(HashMap::new());
}

/// Official OpenCode model documents.
///
/// The two inference lists are the served catalogs for each provider. The
/// Console list is the account's usable set across providers; it is
/// `Cache-Control: private, no-store` and is never cached here.
pub(crate) const OPENCODE_ZEN_MODELS_URL: &str = "https://opencode.ai/inference/v1/models";
pub(crate) const OPENCODE_GO_MODELS_URL: &str = "https://opencode.ai/inference/go/v1/models";
pub(crate) const OPENCODE_CONSOLE_MODELS_URL: &str = "https://opencode.ai/console/api/v1/models";

/// Fireworks' serverless coding model list. Fetched with the provider's
/// Bearer key; the inference API base (`/inference/v1`, Chat Completions and
/// Responses) is the preset base URL.
pub(crate) const FIREWORKS_SERVERLESS_MODELS_URL: &str =
    "https://api.fireworks.ai/v1/serverless/models?use_cases=coding";

/// Model lists change often, so a list is fresh for a short window and then
/// revalidated with its ETag/Last-Modified.
const OPENCODE_CATALOG_TTL: Duration = Duration::from_secs(5 * 60);
/// How long a previous list may answer while a refresh keeps failing. A
/// rejected credential never uses it.
const OPENCODE_CATALOG_STALE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const DISCOVERED_MODELS_TTL: Duration = Duration::from_secs(300);

/// The only Copilot API hosts HARU will send a Copilot credential to.
///
/// GitHub's allowlist reference documents `*.githubcopilot.com` and the
/// plan-scoped `*.individual`, `*.business` and `*.enterprise` subdomains.
/// These four `api.` origins are the concrete hosts Copilot clients receive
/// from discovery. Anything else — including lookalike domains, userinfo,
/// ports, paths, queries or fragments — is rejected rather than trusted.
pub(crate) const GITHUB_COPILOT_API_HOSTS: &[&str] = &[
    "api.githubcopilot.com",
    "api.individual.githubcopilot.com",
    "api.business.githubcopilot.com",
    "api.enterprise.githubcopilot.com",
];

/// Validate and canonicalize an HTTPS origin against an exact host allowlist.
///
/// Returns `https://<host>` with no credentials, port, path, query or fragment.
pub(crate) fn validate_https_origin(
    raw: &str,
    allowed_hosts: &[&str],
) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2_048 {
        return Err("endpoint is empty or too long");
    }
    let url = Url::parse(trimmed).map_err(|_| "endpoint is not a valid URL")?;
    if url.scheme() != "https" {
        return Err("endpoint must use HTTPS");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("endpoint must not contain credentials");
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err("endpoint must use the HTTPS default port");
    }
    if !matches!(url.path(), "" | "/") {
        return Err("endpoint must not contain a path");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("endpoint must not contain a query or fragment");
    }
    let host = url.host_str().ok_or("endpoint has no host")?;
    if !allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(host))
    {
        return Err("endpoint host is not allowed");
    }
    Ok(format!("https://{}", host.to_ascii_lowercase()))
}

/// Validate a Copilot API base returned by GitHub discovery or loaded from the
/// encrypted provider store. Never fall back to an untrusted value.
pub(crate) fn validate_github_copilot_api_base(raw: &str) -> Result<String, String> {
    validate_https_origin(raw, GITHUB_COPILOT_API_HOSTS)
        .map_err(|reason| format!("GitHub Copilot returned an unsupported API endpoint: {reason}"))
}

fn is_github_copilot_host(host: &str) -> bool {
    host == "githubcopilot.com" || host.ends_with(".githubcopilot.com")
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

/// Follow redirects only within the same HTTPS origin. A provider that
/// redirects a credentialed request to another host is stopped, so the
/// Authorization header cannot be forwarded cross-origin.
pub(crate) fn same_origin_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.stop();
        }
        let Some(previous) = attempt.previous().last() else {
            return attempt.follow();
        };
        if same_origin(previous, attempt.url()) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One wire API a provider serves for a model.
///
/// A model can be reachable over several APIs (`chat-completions`,
/// `responses`, `messages`, ...). The harness picks the best route it speaks
/// instead of hiding the model because its first route is foreign.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelRoute {
    /// Catalog route id: `chat-completions`, `responses`, `messages`, ...
    pub api: String,
    /// Base URL for this API when the provider publishes one per route.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Whether the native harness can run this route.
    pub supported: bool,
    /// The reasoning field this route returns and expects replayed
    /// (`reasoning_content`, `reasoning_details`, ...). `None` when the
    /// provider published no compatibility hint - never guessed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_field: Option<String>,
}

impl ModelRoute {
    pub fn new(api: impl Into<String>, base_url: Option<String>) -> Self {
        let api = api.into();
        let supported = crate::llm::DialectId::from_route(&api).is_some();
        ModelRoute {
            api,
            base_url,
            supported,
            reasoning_field: None,
        }
    }

    /// Attach the payload's `compatibility.reasoning_field`, if any.
    pub fn with_reasoning_field(mut self, reasoning_field: Option<String>) -> Self {
        self.reasoning_field = reasoning_field;
        self
    }
}

/// The route the harness should use for a model.
///
/// Chat Completions wins when a model serves several APIs (the broadest
/// compatibility and the shape every provider accepts), then Responses, then
/// Messages. An unsupported route is still returned last so the picker can
/// explain why the model cannot run instead of silently dropping it.
pub fn preferred_route(routes: &[ModelRoute]) -> Option<&ModelRoute> {
    const PREFERENCE: &[&str] = &["chat-completions", "responses", "messages"];
    for api in PREFERENCE {
        if let Some(route) = routes.iter().find(|route| route.api == *api) {
            return Some(route);
        }
    }
    routes.first()
}

/// Go subscription policy published on a Go model row.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GoModelMetadata {
    /// Per-plan monthly usage limits (`go`, `go-plus`, `go-teams`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly_usage: Option<Value>,
    /// Whether the provider trains on requests to this model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub training: Option<bool>,
    /// Zero data retention.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zdr: Option<bool>,
    /// Some regions are refused for this model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limited_regions: Option<bool>,
}

impl GoModelMetadata {
    fn has_values(&self) -> bool {
        self.monthly_usage.is_some()
            || self.training.is_some()
            || self.zdr.is_some()
            || self.limited_regions.is_some()
    }
}

/// Compact policy and capability metadata.
///
/// Every member is optional and omitted when the document does not publish
/// it; nothing is inferred. `modalities`, `cost` and `capabilities` are kept
/// as the document wrote them (a compact pass-through), while Go policy and
/// availability are named.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ProviderModelMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub go: Option<GoModelMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modalities: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Value>,
    /// `availability` or `status` marker from the document (`beta`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub availability: Option<String>,
}

impl ProviderModelMetadata {
    fn has_values(&self) -> bool {
        self.go.is_some()
            || self.modalities.is_some()
            || self.cost.is_some()
            || self.capabilities.is_some()
            || self.availability.is_some()
    }
}

/// A model entry surfaced to the UI (either live-fetched or preset).
#[derive(Debug, Clone, Serialize)]
pub struct ProviderModel {
    pub id: String,
    pub name: Option<String>,
    pub context: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output: Option<u32>,
    pub supports_thinking: bool,
    pub thinking_levels: Vec<String>,
    /// Wire APIs the provider serves for this model. Empty means the provider
    /// published no route information (treated as Chat Completions).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<ModelRoute>,
    /// The provider marks this model retired. Pickers must not offer it.
    #[serde(skip_serializing_if = "is_false")]
    pub deprecated: bool,
    /// Successor id when the provider's payload names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    /// Every published price (base, cache and overrides) is zero. `None` when
    /// the payload carries no cost information; never guessed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free: Option<bool>,
    /// Compact policy/capability metadata. Omitted when the payload
    /// publishes none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<ProviderModelMetadata>,
}

impl ProviderModel {
    pub fn route(&self, api: &str) -> Option<&ModelRoute> {
        self.routes.iter().find(|route| route.api == api)
    }

    pub fn preferred_route(&self) -> Option<&ModelRoute> {
        preferred_route(&self.routes)
    }

    /// The reasoning field of the route the harness would use, if published.
    pub fn reasoning_field(&self) -> Option<&str> {
        self.preferred_route()
            .and_then(|route| route.reasoning_field.as_deref())
    }
}

/// Offline fallback catalog entry for a provider.
#[derive(Debug, Clone)]
pub struct ProviderPreset {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub models: Vec<&'static str>,
    pub supports_thinking: bool,
    pub thinking_levels: Vec<&'static str>,
    pub default_model: &'static str,
}

/// Built-in catalog, used as offline fallback and default config.
/// Constructed once per process (`presets()` was rebuilding the whole vec of
/// allocated strings on every lookup, including per-request model probes).
///
/// The lists here are only a cold-start fallback for provider setup. Live
/// discovery is authoritative, and there is deliberately no per-model policy
/// (no pinned retirements, no cross-provider allowlists): the official
/// documents decide what is offered.
fn build_presets() -> Vec<ProviderPreset> {
    vec![
        ProviderPreset {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            models: vec!["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna"],
            supports_thinking: true,
            thinking_levels: vec!["none", "low", "medium", "high", "xhigh", "max"],
            default_model: "gpt-5.6-sol",
        },
        ProviderPreset {
            id: "anthropic".to_string(),
            name: "Anthropic".to_string(),
            base_url: "https://api.anthropic.com".to_string(),
            models: vec![
                "claude-fable-5",
                "claude-opus-5",
                "claude-sonnet-5",
                "claude-haiku-4-5",
            ],
            supports_thinking: true,
            thinking_levels: vec!["low", "medium", "high"],
            default_model: "claude-opus-5",
        },
        ProviderPreset {
            id: "gemini".to_string(),
            name: "Gemini".to_string(),
            base_url: "https://generativelanguage.googleapis.com".to_string(),
            models: vec![
                "gemini-3.5-flash",
                "gemini-3.5-pro",
                "gemini-3.5-flash-lite",
            ],
            supports_thinking: true,
            thinking_levels: vec!["none", "low", "medium", "high"],
            default_model: "gemini-3.5-flash",
        },
        ProviderPreset {
            id: "deepseek".to_string(),
            name: "DeepSeek".to_string(),
            base_url: "https://api.deepseek.com".to_string(),
            models: vec!["deepseek-v4-pro", "deepseek-v4-flash"],
            supports_thinking: true,
            thinking_levels: vec!["off", "on"],
            default_model: "deepseek-v4-flash",
        },
        ProviderPreset {
            id: "opencode".to_string(),
            name: "OpenCode".to_string(),
            base_url: "https://opencode.ai/inference/openai/v1".to_string(),
            models: vec![
                "deepseek-v4.1-flash",
                "claude-fable-5",
                "claude-sonnet-5-5",
                "gpt-5-codex",
                "qwen3.6-plus-free",
                "flint-40b-free",
                "tidepool-alpha-free",
            ],
            supports_thinking: true,
            thinking_levels: vec!["low", "high", "max"],
            default_model: "tidepool-alpha-free",
        },
        ProviderPreset {
            id: "opencode-go".to_string(),
            name: "OpenCode Go".to_string(),
            base_url: "https://opencode.ai/inference/go/openai/v1".to_string(),
            // The live catalog wins; this is the offline fallback.
            models: vec![
                "deepseek-v4.1-flash",
                "kimi-k3",
                "kimi-k2.7-code",
                "mimo-v2.6-pro",
                "cat-jam-free",
                "hy3",
                "qwen4-max",
                "qwen3.7-plus",
            ],
            supports_thinking: true,
            thinking_levels: vec!["low", "high", "max"],
            default_model: "deepseek-v4.1-flash",
        },
        ProviderPreset {
            id: "grok".to_string(),
            name: "Grok".to_string(),
            base_url: "https://api.x.ai/v1".to_string(),
            models: vec!["grok-4.5", "grok-4.3", "grok-build-0.1"],
            supports_thinking: true,
            thinking_levels: vec!["off", "on"],
            default_model: "grok-4.5",
        },
        ProviderPreset {
            id: "kimi".to_string(),
            name: "Kimi".to_string(),
            base_url: "https://api.moonshot.ai/v1".to_string(),
            models: vec!["kimi-k3", "kimi-k2.7-code", "kimi-k2.6"],
            supports_thinking: true,
            thinking_levels: vec!["off", "on"],
            default_model: "kimi-k3",
        },
        ProviderPreset {
            id: "glm".to_string(),
            name: "GLM (Z.AI API)".to_string(),
            base_url: "https://api.z.ai/api/paas/v4".to_string(),
            models: vec!["glm-5.2", "glm-5.1", "glm-5", "glm-4.7-flashx"],
            supports_thinking: true,
            thinking_levels: vec!["off", "on"],
            default_model: "glm-5.2",
        },
        ProviderPreset {
            // The GLM Coding Plan is a subscription with its own OpenAI-compatible
            // endpoint. A general Z.AI API key is billed pay-as-you-go and must use
            // `glm`; the two keys are not interchangeable.
            id: "glm-coding".to_string(),
            name: "GLM Coding Plan".to_string(),
            base_url: "https://api.z.ai/api/coding/paas/v4".to_string(),
            models: vec!["glm-5.3", "glm-5.3-flash", "glm-5.2", "glm-4.7-flashx"],
            supports_thinking: true,
            thinking_levels: vec!["off", "on"],
            default_model: "glm-5.3",
        },
        ProviderPreset {
            // Kimi Code is a subscription endpoint. It is deliberately separate
            // from `kimi` (Moonshot's pay-per-token platform): the keys and base
            // URLs reject each other with a bare 401.
            id: "kimi-code".to_string(),
            name: "Kimi Code".to_string(),
            base_url: "https://api.kimi.com/coding/v1".to_string(),
            models: vec![
                "kimi-for-coding",
                "kimi-for-coding-highspeed",
                "k3",
                "k3-256k",
                "kimi-k2.7-code",
                "kimi-k2.7-code-highspeed",
            ],
            supports_thinking: true,
            thinking_levels: vec!["low", "high", "max"],
            default_model: "kimi-for-coding",
        },
        ProviderPreset {
            // Command Code's official Provider API is OpenAI- and
            // Anthropic-compatible. The live `/models` document carries
            // `supported_endpoints`; this list is only the offline fallback.
            id: "commandcode".to_string(),
            name: "Command Code".to_string(),
            base_url: "https://api.commandcode.ai/provider/v1".to_string(),
            models: vec![
                "deepseek/deepseek-v4.1-flash",
                "glm-5.3-flash",
                "kimi-k3",
                "qwen4-max",
                "gpt-5.6-sol",
            ],
            supports_thinking: true,
            thinking_levels: vec!["low", "medium", "high"],
            default_model: "deepseek/deepseek-v4.1-flash",
        },
        ProviderPreset {
            // Fireworks serves OpenAI-compatible Chat Completions (and
            // Responses) on one inference API, reached with a Bearer `fw_…`
            // key. The same API reaches the Nexus Auto router as the `auto`
            // model. The live serverless coding list is authoritative; this
            // list is only the offline fallback.
            id: "fireworks".to_string(),
            name: "Fireworks AI".to_string(),
            base_url: "https://api.fireworks.ai/inference/v1".to_string(),
            models: vec![
                "auto",
                "glm-latest",
                "kimi-latest",
                "deepseek-v4p1-flash-1017-ultrafast",
            ],
            supports_thinking: true,
            thinking_levels: vec!["low", "medium", "high"],
            default_model: "auto",
        },
        ProviderPreset {
            // A GitHub fine-grained token with the Copilot Requests permission.
            // The live `/models` list decides which route serves each model.
            id: "github-copilot".to_string(),
            name: "GitHub Copilot".to_string(),
            base_url: "https://api.githubcopilot.com".to_string(),
            models: vec!["gpt-4.1", "gpt-4o"],
            supports_thinking: true,
            thinking_levels: vec!["off", "low", "medium", "high"],
            default_model: "gpt-4.1",
        },
        ProviderPreset {
            id: "mimo".to_string(),
            name: "MiMo".to_string(),
            base_url: "https://api.mimo.xiaomi.com/v1".to_string(),
            models: vec!["mimo-v2.5-pro", "mimo-v2-pro", "mimo-v2-flash"],
            supports_thinking: true,
            thinking_levels: vec!["off", "on"],
            default_model: "mimo-v2.5-pro",
        },
        ProviderPreset {
            id: "phi".to_string(),
            name: "Phi (Foundry MaaS)".to_string(),
            base_url: "https://models.azure.com".to_string(),
            models: vec!["Phi-5"],
            supports_thinking: false,
            thinking_levels: vec![],
            default_model: "Phi-5",
        },
        ProviderPreset {
            id: "custom".to_string(),
            name: "Custom (OpenAI-compatible)".to_string(),
            base_url: String::new(),
            models: vec![],
            supports_thinking: true,
            thinking_levels: vec!["off", "low", "medium", "high"],
            default_model: "",
        },
    ]
}

lazy_static! {
    static ref PRESET_CATALOG: Vec<ProviderPreset> = build_presets();
}

/// The built-in catalog, built once per process.
pub fn presets() -> &'static [ProviderPreset] {
    &PRESET_CATALOG
}

/// Look up the built-in catalog entry for a provider id.
///
/// This is the offline fallback only; the official model lists in
/// [`opencode_catalog`] are authoritative for OpenCode. The offline fallback
/// in `provider_store` reads its models from here.
pub fn preset(provider: &str) -> Option<ProviderPreset> {
    let id = provider.trim().to_lowercase();
    presets().iter().find(|p| p.id == id).cloned()
}

/// Default base URL for a provider (empty for `custom`, which the user fills).
pub fn default_base_url(provider: &str) -> String {
    preset(provider).map(|p| p.base_url).unwrap_or_default()
}

fn models_url(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        format!(
            "{}/models",
            base.trim_end_matches("/chat/completions")
                .trim_end_matches('/')
        )
    } else {
        format!("{}/models", base)
    }
}

fn discovery_key(provider: &str, endpoint: &str) -> (String, String) {
    let base = endpoint.trim().trim_end_matches('/');
    // Both the stored base and a resolved turn URL normalize to the same key:
    // `/chat/completions` / `/messages` name the wire API, and a trailing
    // `/v1` is the version prefix, not a different service.
    let base = base
        .strip_suffix("/chat/completions")
        .or_else(|| base.strip_suffix("/messages"))
        .unwrap_or(base)
        .trim_end_matches('/');
    let base = base.strip_suffix("/v1").unwrap_or(base);
    (provider.to_owned(), base.to_owned())
}

/// A discovered-model key scoped to the credential that fetched it, so a
/// runtime lookup can never read a list from a previous account.
fn discovered_key(provider: &str, endpoint: &str, credential: &str) -> (String, String, String) {
    let (provider, base) = discovery_key(provider, endpoint);
    (provider, base, credential.to_owned())
}

pub(crate) fn cached_discovered_model(
    provider: &str,
    endpoint: &str,
    model: &str,
) -> Option<ProviderModel> {
    let credential = stored_credential_fingerprint(provider);
    let key = discovered_key(provider, endpoint, &credential);
    let cache = DISCOVERED_MODELS.lock();
    let (at, models) = cache.get(&key)?;
    if at.elapsed() >= DISCOVERED_MODELS_TTL {
        return None;
    }
    models
        .iter()
        .find(|row| row.id.eq_ignore_ascii_case(model))
        .cloned()
}

fn openai_name(m: &serde_json::Value) -> Option<String> {
    m.get("name")
        .and_then(|v| v.as_str())
        .or_else(|| m.get("display_name").and_then(|v| v.as_str()))
        .map(|s| s.to_string())
}

fn openai_context(m: &serde_json::Value) -> Option<u32> {
    positive_token_limit(
        m,
        &["context_window", "context_length", "context", "max_context"],
    )
}

fn positive_token_limit(m: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter()
        .filter_map(|k| m.get(*k).and_then(|v| v.as_u64()))
        .filter_map(|limit| u32::try_from(limit).ok())
        .find(|limit| *limit > 0)
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}...", &s[..max])
    }
}

/// Whether a catalog row is retired.
///
/// OpenCode's catalog carries `status` (currently `"deprecated"`, `"beta"` or
/// absent). Other OpenAI-compatible documents use a boolean flag instead, so
/// both shapes are accepted.
fn model_is_retired(model: &Value) -> bool {
    let status = model
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if matches!(
        status.as_str(),
        "deprecated" | "retired" | "sunset" | "removed"
    ) {
        return true;
    }
    ["deprecated", "retired", "sunset"]
        .iter()
        .any(|key| model.get(*key).and_then(Value::as_bool).unwrap_or(false))
}

/// Successor id when the payload names one.
///
/// OpenCode's catalog does not publish a replacement (only `status`); the
/// replacement arrives in the `410 ModelDeprecated` error body. Some
/// OpenAI-compatible `/models` documents do include it inline.
fn model_replacement(model: &Value) -> Option<String> {
    for source in [
        Some(model),
        model.get("metadata"),
        model.get("meta"),
        model.get("deprecation"),
    ]
    .into_iter()
    .flatten()
    {
        for key in [
            "replacement",
            "replacement_model",
            "replacementModel",
            "successor",
            "deprecated_by",
            "superseded_by",
        ] {
            if let Some(value) = source
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// `(deprecated, replacement)` for one model row.
fn model_metadata(model: &Value) -> (bool, Option<String>) {
    (model_is_retired(model), model_replacement(model))
}

/// Every wire API a model advertises, with the per-route base URL.
///
/// `api` is an object keyed by route id in the OpenCode catalog. A document
/// that only carries `recommended_api` still yields one route. An empty result
/// means "no route information", which callers treat as Chat Completions.
fn model_routes(model: &Value) -> Vec<ModelRoute> {
    if let Some(routes) = model.get("api").and_then(Value::as_object) {
        return routes
            .iter()
            .map(|(api, config)| {
                let reasoning_field = config
                    .get("compatibility")
                    .and_then(|compatibility| compatibility.get("reasoning_field"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                ModelRoute::new(
                    api.clone(),
                    config
                        .get("base_url")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                )
                .with_reasoning_field(reasoning_field)
            })
            .collect();
    }
    model
        .get("recommended_api")
        .and_then(Value::as_str)
        .map(|api| vec![ModelRoute::new(api, None)])
        .unwrap_or_default()
}

/// One provider's official model list, with the validators needed to refresh
/// it without re-downloading an unchanged document.
#[derive(Debug, Clone)]
struct OpencodeCatalogEntry {
    fetched_at: Instant,
    /// Fingerprint of the credential the list was fetched with. Inference
    /// lists are entitlement-filtered when a key is sent, so a new key must
    /// not inherit the previous key's rows.
    credential: String,
    etag: Option<String>,
    last_modified: Option<String>,
    models: Vec<ProviderModel>,
}

/// Per-provider cache for the official OpenCode lists.
///
/// Entries are keyed by provider id, so a Go list can never be served for Zen
/// (or the reverse). Entitlement changes are detected by credential
/// fingerprint instead of clearing the cache on every credential write.
#[derive(Default)]
struct OpencodeCatalogCache {
    entries: HashMap<String, OpencodeCatalogEntry>,
    refreshing: HashSet<String>,
}

impl OpencodeCatalogCache {
    fn fresh(&self, provider: &str, credential: &str, now: Instant) -> Option<Vec<ProviderModel>> {
        let entry = self.entries.get(provider)?;
        if entry.credential != credential
            || now.saturating_duration_since(entry.fetched_at) >= OPENCODE_CATALOG_TTL
        {
            return None;
        }
        Some(entry.models.clone())
    }

    /// The last stored list for a provider, ignoring TTL but not credential.
    /// Used after a 304, where the server has just confirmed the stored
    /// document is current.
    fn peek(&self, provider: &str, credential: &str) -> Option<Vec<ProviderModel>> {
        self.entries
            .get(provider)
            .filter(|entry| entry.credential == credential)
            .map(|entry| entry.models.clone())
    }

    /// A previous list that may still answer during a failed refresh. It is
    /// never used after a rejected credential.
    fn stale(&self, provider: &str, now: Instant) -> Option<Vec<ProviderModel>> {
        let entry = self.entries.get(provider)?;
        if now.saturating_duration_since(entry.fetched_at) >= OPENCODE_CATALOG_STALE_TTL {
            return None;
        }
        Some(entry.models.clone())
    }

    fn validators(&self, provider: &str, credential: &str) -> (Option<String>, Option<String>) {
        self.entries
            .get(provider)
            .filter(|entry| entry.credential == credential)
            .map(|entry| (entry.etag.clone(), entry.last_modified.clone()))
            .unwrap_or((None, None))
    }

    fn touch(&mut self, provider: &str, now: Instant) {
        if let Some(entry) = self.entries.get_mut(provider) {
            entry.fetched_at = now;
        }
    }

    fn store(
        &mut self,
        provider: &str,
        credential: &str,
        models: Vec<ProviderModel>,
        etag: Option<String>,
        last_modified: Option<String>,
        now: Instant,
    ) {
        self.entries.insert(
            provider.to_string(),
            OpencodeCatalogEntry {
                fetched_at: now,
                credential: credential.to_string(),
                etag,
                last_modified,
                models,
            },
        );
    }

    fn remove(&mut self, provider: &str) {
        self.entries.remove(provider);
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Releases the refresh slot even when the fetch returns early with `?`.
struct RefreshGuard {
    slot: String,
}

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        OPENCODE_CATALOG.lock().refreshing.remove(&self.slot);
    }
}

fn begin_refresh(slot: &str) -> Option<RefreshGuard> {
    let mut cache = OPENCODE_CATALOG.lock();
    if !cache.refreshing.insert(slot.to_string()) {
        return None;
    }
    Some(RefreshGuard {
        slot: slot.to_string(),
    })
}

/// Drop every cached OpenCode list (logout, explicit reset). Ordinary
/// credential changes are handled by the credential fingerprint.
pub(crate) fn invalidate_opencode_catalog() {
    OPENCODE_CATALOG.lock().clear();
}

/// The official inference list URL for one OpenCode provider.
pub(crate) fn opencode_models_url(provider: &str) -> Option<&'static str> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "opencode" => Some(OPENCODE_ZEN_MODELS_URL),
        "opencode-go" => Some(OPENCODE_GO_MODELS_URL),
        _ => None,
    }
}

fn normalize_opencode_provider(provider: &str) -> Result<&'static str, String> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "opencode" => Ok("opencode"),
        "opencode-go" => Ok("opencode-go"),
        other => Err(format!("Unknown OpenCode provider '{other}'")),
    }
}

/// Fingerprint of a credential for cache scoping. The key itself is never
/// stored in the cache; only this one-way digest is.
fn credential_fingerprint(api_key: Option<&str>) -> String {
    match api_key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(key.as_bytes());
            hex::encode(digest)
        }
        None => "anonymous".to_string(),
    }
}

/// Fingerprint of the credential currently stored for a provider.
///
/// Runtime lookups must not serve a list fetched with a different key (for
/// example a previous OpenCode account token). `get_credential` is memoized by
/// the provider store, so this is a cache read plus one decrypt; it is never
/// called while a catalog lock is held.
fn stored_credential_fingerprint(provider: &str) -> String {
    let key =
        crate::provider_store::get_credential(provider).and_then(|credential| credential.api_key);
    credential_fingerprint(key.as_deref())
}

/// Which OpenCode inference family a base URL names.
///
/// Go lives below the same host as Zen, so the path decides. A URL outside
/// OpenCode (a proxy, a custom connection) has no family and is left alone.
fn opencode_base_family(base_url: &str) -> Option<&'static str> {
    let url = base_url.trim().to_ascii_lowercase();
    if !url.contains("opencode.ai") {
        return None;
    }
    if url.contains("/inference/go/") || url.contains("/zen/go/") {
        return Some("opencode-go");
    }
    if url.contains("/inference/") || url.contains("/zen/") {
        return Some("opencode");
    }
    None
}

/// Routes that belong to this provider.
///
/// A Go row can never carry a Zen base (or the reverse), so a model is only
/// ever sent to its own subscription's inference family. Routes with no
/// OpenCode family are kept: they belong to a user's own proxy.
fn scoped_routes(provider: &str, model: &Value) -> Vec<ModelRoute> {
    model_routes(model)
        .into_iter()
        .filter(
            |route| match route.base_url.as_deref().and_then(opencode_base_family) {
                Some(family) => family == provider,
                None => true,
            },
        )
        .collect()
}

fn reasoning_metadata(model: &Value) -> (bool, Vec<String>) {
    let reasoning = model.get("capabilities").and_then(|c| c.get("reasoning"));
    let toggle = reasoning
        .and_then(|r| r.get("toggle"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let supported = reasoning
        .and_then(|r| r.get("supported"))
        .and_then(Value::as_bool)
        .unwrap_or(toggle);
    let mut levels: Vec<String> = reasoning
        .and_then(|r| r.get("effort"))
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if supported && levels.is_empty() && toggle {
        levels = vec!["off".to_string(), "on".to_string()];
    }
    (supported, levels)
}

/// `true`/`false` when the document prices the model; `None` when it carries
/// no cost information at all.
///
/// Every `price` field anywhere under `cost` must be zero - base prices,
/// cache prices and conditional overrides - so a zero base price with a paid
/// override is not called free.
fn model_is_free(model: &Value) -> Option<bool> {
    let cost = model.get("cost")?;
    let mut found = false;
    let zero = prices_are_zero(cost, &mut found);
    found.then_some(zero)
}

fn prices_are_zero(value: &Value, found: &mut bool) -> bool {
    match value {
        Value::Object(map) => map.iter().all(|(key, child)| {
            if key == "price" {
                if let Some(price) = child.as_f64() {
                    *found = true;
                    return price == 0.0;
                }
                true
            } else {
                prices_are_zero(child, found)
            }
        }),
        Value::Array(rows) => rows.iter().all(|row| prices_are_zero(row, found)),
        _ => true,
    }
}

fn model_type_is_chat(model: &Value) -> bool {
    model
        .get("type")
        .and_then(Value::as_str)
        .map(|kind| kind.eq_ignore_ascii_case("chat"))
        .unwrap_or(true)
}

fn go_metadata(go: &Value) -> Option<GoModelMetadata> {
    let metadata = GoModelMetadata {
        monthly_usage: go
            .get("monthly_usage")
            .filter(|value| !value.is_null())
            .cloned(),
        training: go.get("training").and_then(Value::as_bool),
        zdr: go.get("zdr").and_then(Value::as_bool),
        limited_regions: go.get("limited_regions").and_then(Value::as_bool),
    };
    metadata.has_values().then_some(metadata)
}

/// Keep the compact metadata a row publishes: Go policy, modalities, cost,
/// capabilities and an availability marker. Nothing is synthesized.
fn compact_metadata(model: &Value) -> Option<ProviderModelMetadata> {
    let metadata = ProviderModelMetadata {
        go: model.get("go").and_then(go_metadata),
        modalities: model.get("modalities").cloned(),
        cost: model.get("cost").cloned(),
        capabilities: model.get("capabilities").cloned(),
        availability: model
            .get("availability")
            .and_then(Value::as_str)
            .or_else(|| model.get("status").and_then(Value::as_str))
            .map(str::to_string),
    };
    metadata.has_values().then_some(metadata)
}

fn parse_opencode_model(provider: &str, fallback_id: &str, model: &Value) -> Option<ProviderModel> {
    if !model_type_is_chat(model) {
        return None;
    }
    // A retired row is never offered, even while a document still carries it.
    let (deprecated, replacement) = model_metadata(model);
    if deprecated {
        return None;
    }
    let id = model
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or(fallback_id)
        .trim();
    if id.is_empty() {
        return None;
    }
    let (supports_thinking, thinking_levels) = reasoning_metadata(model);
    Some(ProviderModel {
        id: id.to_string(),
        name: model
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string),
        context: positive_token_limit(&model["limit"], &["context"]),
        max_output: positive_token_limit(&model["limit"], &["output"]),
        supports_thinking,
        thinking_levels,
        routes: scoped_routes(provider, model),
        deprecated: false,
        replacement,
        free: model_is_free(model),
        metadata: compact_metadata(model),
    })
}

fn sort_models(models: &mut [ProviderModel]) {
    models.sort_by(|a, b| {
        a.name
            .as_deref()
            .unwrap_or(&a.id)
            .to_lowercase()
            .cmp(&b.name.as_deref().unwrap_or(&b.id).to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Parse one official inference list (OpenAI's list shape) for exactly one
/// provider. The provider label scopes the routes; rows are never re-keyed to
/// the other OpenCode provider.
///
/// Every runnable and non-runnable chat model is kept: a model the harness
/// cannot run is still returned so the picker can show it disabled with a
/// reason instead of silently disappearing.
fn parse_opencode_models(provider: &str, json: &Value) -> Vec<ProviderModel> {
    let rows = json
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| json.as_array());
    let Some(rows) = rows else {
        return Vec::new();
    };
    let mut out: Vec<ProviderModel> = Vec::new();
    for model in rows {
        let Some(row) = parse_opencode_model(provider, "", model) else {
            continue;
        };
        if out
            .iter()
            .any(|existing| existing.id.eq_ignore_ascii_case(&row.id))
        {
            continue;
        }
        out.push(row);
    }
    sort_models(&mut out);
    out
}

/// Parse the Console list (`{ provider: { models: { id: row } } }`).
///
/// Only `opencode` and `opencode-go` are returned. A workspace connection
/// (`console-*`) is a different provider and is never folded into either
/// OpenCode provider.
fn parse_opencode_console(json: &Value) -> Vec<(String, ProviderModel)> {
    let mut out = Vec::new();
    for provider in ["opencode", "opencode-go"] {
        let Some(models) = json
            .get(provider)
            .and_then(|p| p.get("models"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        for (fallback_id, model) in models {
            if let Some(row) = parse_opencode_model(provider, fallback_id, model) {
                out.push((provider.to_string(), row));
            }
        }
    }
    out
}

/// The Console list decides Zen entitlement only. Go is authorized by its own
/// API key, so a Console response (which may include Go models) never changes
/// the Go list.
pub(crate) fn console_entitles(provider: &str) -> bool {
    provider.trim().eq_ignore_ascii_case("opencode")
}

/// Console rows for one provider, keeping Go and Zen isolated.
pub(crate) fn console_models_for(
    provider: &str,
    console: &[(String, ProviderModel)],
) -> Vec<ProviderModel> {
    if !console_entitles(provider) {
        return Vec::new();
    }
    console
        .iter()
        .filter(|(provider_id, _)| provider_id == provider)
        .map(|(_, model)| model.clone())
        .collect()
}

/// The first runnable free model.
///
/// Only rows from the given list are considered, and a paid row is never
/// returned as an automatic fallback: a caller with no free model keeps its
/// existing selection. `None` cost information is not treated as free.
pub(crate) fn default_model_from(models: &[ProviderModel]) -> Option<String> {
    models
        .iter()
        .filter(|model| model.free == Some(true))
        .filter(|model| model.preferred_route().is_some_and(|route| route.supported))
        .map(|model| model.id.clone())
        .next()
}

/// The best cached default for a provider, or `None` when its list is cold.
pub(crate) fn cached_opencode_default(provider: &str) -> Option<String> {
    if opencode_models_url(provider).is_none() {
        return None;
    }
    let credential = stored_credential_fingerprint(provider);
    let models = OPENCODE_CATALOG
        .lock()
        .fresh(provider, &credential, Instant::now())?;
    default_model_from(&models)
}

pub(crate) fn cached_opencode_model(provider: &str, model: &str) -> Option<ProviderModel> {
    if opencode_models_url(provider).is_none() {
        return None;
    }
    // Config syntax may qualify the model with its provider
    // (`opencode-go/subq-savant-1.4-free`); the catalog keys are bare ids.
    let model = model
        .strip_prefix(provider)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(model);
    // Scope the lookup to the credential currently stored for this provider:
    // a list fetched with a previous account token is not served.
    let credential = stored_credential_fingerprint(provider);
    let models = OPENCODE_CATALOG
        .lock()
        .fresh(provider, &credential, Instant::now())?;
    models
        .into_iter()
        .find(|row| row.id.eq_ignore_ascii_case(model))
}

/// The row for one model from whichever catalog cached it. `endpoint` is the
/// resolved turn URL; it only widens the discovered-model cache key.
fn cached_model_for(provider: &str, endpoint: Option<&str>, model: &str) -> Option<ProviderModel> {
    cached_opencode_model(provider, model).or_else(|| {
        endpoint.and_then(|endpoint| cached_discovered_model(provider, endpoint, model))
    })
}

/// The route the harness should use for one model, from whichever catalog
/// cached it.
pub(crate) fn cached_model_route(
    provider: &str,
    endpoint: Option<&str>,
    model: &str,
) -> Option<ModelRoute> {
    cached_model_for(provider, endpoint, model)?
        .preferred_route()
        .cloned()
}

/// The reasoning field one model's chosen route returns and expects replayed.
///
/// Runtime uses this instead of assuming `reasoning_content`: OpenCode models
/// can publish a different field (`reasoning_details` for
/// `iceman-contributor-free`). `None` means the payload published no hint.
pub fn cached_reasoning_field(
    provider: &str,
    endpoint: Option<&str>,
    model: &str,
) -> Option<String> {
    cached_model_for(provider, endpoint, model)?
        .reasoning_field()
        .map(str::to_string)
}

enum OpencodeList {
    NotModified,
    Models {
        models: Vec<ProviderModel>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

fn header_string(
    headers: &reqwest::header::HeaderMap,
    name: reqwest::header::HeaderName,
) -> Option<String> {
    headers.get(name)?.to_str().ok().map(str::to_string)
}

async fn fetch_opencode_list(
    provider: &str,
    api_key: Option<&str>,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<OpencodeList, String> {
    let url = opencode_models_url(provider)
        .ok_or_else(|| format!("Unknown OpenCode provider '{provider}'"))?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(same_origin_redirect_policy())
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let mut request = client
        .get(url)
        .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")));
    if let Some(key) = api_key.map(str::trim).filter(|key| !key.is_empty()) {
        request = request.header("Authorization", format!("Bearer {key}"));
    }
    if let Some(etag) = etag {
        request = request.header("If-None-Match", etag);
    }
    if let Some(last_modified) = last_modified {
        request = request.header("If-Modified-Since", last_modified);
    }
    let response = request
        .send()
        .await
        .map_err(|e| format!("OpenCode model list fetch failed ({provider}): {e}"))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(OpencodeList::NotModified);
    }
    if !status.is_success() {
        return Err(format!("{provider} returned HTTP {}", status.as_u16()));
    }
    let etag = header_string(response.headers(), reqwest::header::ETAG);
    let last_modified = header_string(response.headers(), reqwest::header::LAST_MODIFIED);
    let json: Value = response
        .json()
        .await
        .map_err(|e| format!("{provider} returned non-JSON: {e}"))?;
    Ok(OpencodeList::Models {
        models: parse_opencode_models(provider, &json),
        etag,
        last_modified,
    })
}

fn is_credential_rejection(error: &str) -> bool {
    error.contains("HTTP 401") || error.contains("HTTP 403")
}

/// Fetch (or reuse) the official OpenCode model list for one provider.
///
/// The list comes from that provider's own endpoint with that provider's own
/// key. A successful response is cached per provider and credential; an
/// unchanged document is revalidated with its ETag/Last-Modified; a transient
/// failure may serve the previous list, but a rejected credential drops it
/// immediately.
pub async fn opencode_catalog_with_key(
    provider: &str,
    api_key: Option<&str>,
) -> Result<Vec<ProviderModel>, String> {
    opencode_catalog_inner(provider, api_key, false).await
}

/// Like [`opencode_catalog_with_key`], but ignores a fresh cache entry and the
/// stale shortcut: an explicit refresh always asks the endpoint.
pub async fn refresh_opencode_catalog_with_key(
    provider: &str,
    api_key: Option<&str>,
) -> Result<Vec<ProviderModel>, String> {
    opencode_catalog_inner(provider, api_key, true).await
}

async fn opencode_catalog_inner(
    provider: &str,
    api_key: Option<&str>,
    force: bool,
) -> Result<Vec<ProviderModel>, String> {
    let provider = normalize_opencode_provider(provider)?;
    let credential = credential_fingerprint(api_key);
    let now = Instant::now();
    if !force {
        let cached = OPENCODE_CATALOG.lock().fresh(provider, &credential, now);
        if let Some(models) = cached {
            return Ok(models);
        }
    }
    let stale = OPENCODE_CATALOG.lock().stale(provider, now);
    let slot = format!("{provider}:{credential}");
    let guard = begin_refresh(&slot);
    if !force && guard.is_none() {
        if let Some(stale) = stale.clone() {
            return Ok(stale);
        }
    }
    let (etag, last_modified) = OPENCODE_CATALOG.lock().validators(provider, &credential);
    let fetched =
        fetch_opencode_list(provider, api_key, etag.as_deref(), last_modified.as_deref()).await;
    match fetched {
        Ok(OpencodeList::NotModified) => {
            let mut cache = OPENCODE_CATALOG.lock();
            cache.touch(provider, Instant::now());
            Ok(cache.peek(provider, &credential).unwrap_or_default())
        }
        Ok(OpencodeList::Models {
            models,
            etag,
            last_modified,
        }) => {
            OPENCODE_CATALOG.lock().store(
                provider,
                &credential,
                models.clone(),
                etag,
                last_modified,
                Instant::now(),
            );
            Ok(models)
        }
        Err(error) => {
            if is_credential_rejection(&error) {
                OPENCODE_CATALOG.lock().remove(provider);
            } else if !force {
                if let Some(stale) = stale {
                    tracing::debug!(
                        target: "haru::provider_models",
                        provider,
                        error = %error,
                        "serving the previous OpenCode model list after a failed refresh"
                    );
                    return Ok(stale);
                }
            }
            Err(error)
        }
    }
}

/// Fetch the list for a provider using its stored credential.
///
/// A blocked credential is withheld, exactly as `resolve_turn` does: the list
/// falls back to the public document instead of sending a denied key.
pub async fn opencode_catalog(provider: &str) -> Result<Vec<ProviderModel>, String> {
    let key = crate::provider_store::get_credential(provider)
        .filter(|credential| credential.availability.is_available())
        .and_then(|credential| credential.api_key);
    opencode_catalog_with_key(provider, key.as_deref()).await
}

/// Fetch the Console list for an account token.
///
/// The response is `Cache-Control: private, no-store`, so it is never cached
/// here. Only the OpenCode providers are parsed out; workspace connections are
/// a different provider.
pub(crate) async fn opencode_console_catalog(
    token: &str,
) -> Result<Vec<(String, ProviderModel)>, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("OpenCode account token is empty".to_string());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(same_origin_redirect_policy())
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let response = client
        .get(OPENCODE_CONSOLE_MODELS_URL)
        .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("OpenCode Console model list failed: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "OpenCode Console returned HTTP {}",
            status.as_u16()
        ));
    }
    let json: Value = response
        .json()
        .await
        .map_err(|e| format!("OpenCode Console returned non-JSON: {e}"))?;
    Ok(parse_opencode_console(&json))
}

fn chat_compatible(model: &Value) -> bool {
    match model.get("supported_endpoints").and_then(Value::as_array) {
        Some(endpoints) => endpoints.iter().any(|endpoint| {
            endpoint
                .as_str()
                .is_some_and(|value| value == "/chat/completions")
        }),
        // Older payloads omit the field; keep the model rather than hiding
        // the whole picker on a shape change.
        None => true,
    }
}

/// Map a Copilot model's `supported_endpoints` onto the shared route ids.
///
/// Copilot serves Chat Completions, Responses and Anthropic Messages from the
/// same origin, and the harness can now speak all three, so a model is kept
/// with every advertised route instead of being dropped for not speaking the
/// first one.
fn copilot_model_routes(model: &Value) -> Vec<ModelRoute> {
    let Some(endpoints) = model.get("supported_endpoints").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut routes: Vec<ModelRoute> = Vec::new();
    for endpoint in endpoints.iter().filter_map(Value::as_str) {
        let api = match endpoint {
            "/chat/completions" => "chat-completions",
            "/responses" => "responses",
            "/v1/messages" | "/messages" => "messages",
            other => other.trim_start_matches('/'),
        };
        if !routes.iter().any(|route| route.api == api) {
            routes.push(ModelRoute::new(api, None));
        }
    }
    routes
}

fn copilot_reasoning_supported(provider: &str, model: &Value) -> Option<bool> {
    if provider != "github-copilot" {
        return None;
    }
    let efforts = model
        .get("capabilities")
        .and_then(|c| c.get("supports"))
        .and_then(|s| s.get("reasoning_effort"))
        .and_then(Value::as_array);
    efforts.map(|levels| !levels.is_empty())
}

/// The synthesized Nexus Auto router row. `free` stays `None`: routing
/// prices depend on the model Nexus selects, which the list does not say.
fn fireworks_auto_model(supports_thinking: bool, thinking_levels: &[String]) -> ProviderModel {
    ProviderModel {
        id: "auto".to_string(),
        name: Some("Nexus Auto".to_string()),
        context: None,
        // The router does not publish a per-model output cap. Reasoning
        // models routinely spend the old 4k unknown-model fallback entirely
        // inside their thinking channel, so reserve a real answer budget.
        // Fireworks clamps max_tokens to the remaining context window.
        max_output: Some(32_768),
        supports_thinking,
        thinking_levels: thinking_levels.to_vec(),
        routes: Vec::new(),
        deprecated: false,
        replacement: None,
        free: None,
        metadata: None,
    }
}

/// Parse Fireworks' serverless coding list, leniently.
///
/// Rows come from a bare array, or an object carrying them under `models`
/// or `data`. A row's id is its `id` field, else its `name` field (a bare
/// string row is taken as the id); rows with neither are skipped, as are
/// duplicate ids (first row wins). The Nexus Auto router (`auto`) is
/// always the first row, named "Nexus Auto": an `auto` row the list does
/// publish keeps its parsed metadata but is renamed and moved first, and
/// when the list omits it the row is synthesized. `free` is only ever set
/// when the payload carries explicit zero prices (see `model_is_free`).
///
/// Dedupe is by exact id only, so a serving-mode suffix is part of the id's
/// identity: `…-ultrafast` (a hyphen-separated final segment) is a distinct
/// row from its non-ultrafast base id and is preserved intact, never
/// normalized or merged away.
fn parse_fireworks_models(
    json: &Value,
    supports_thinking: bool,
    thinking_levels: &[String],
) -> Vec<ProviderModel> {
    let rows = json
        .as_array()
        .or_else(|| json.get("models").and_then(Value::as_array))
        .or_else(|| json.get("data").and_then(Value::as_array));
    let mut upstream_auto: Option<ProviderModel> = None;
    let mut out: Vec<ProviderModel> = Vec::new();
    if let Some(rows) = rows {
        for m in rows {
            let (id, id_from_name) = match m {
                Value::String(s) => (s.trim().to_string(), false),
                _ => match m
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(id) => (id.to_string(), false),
                    None => match m
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(name) => (name.to_string(), true),
                        None => continue,
                    },
                },
            };
            if id.is_empty() {
                continue;
            }
            let name = m
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    if id_from_name {
                        None
                    } else {
                        m.get("name").and_then(Value::as_str).map(str::to_string)
                    }
                });
            let (deprecated, replacement) = model_metadata(m);
            let row = ProviderModel {
                id: id.clone(),
                name,
                context: openai_context(m)
                    .or_else(|| positive_token_limit(&m["limit"], &["context"]))
                    .or_else(|| {
                        positive_token_limit(
                            &m["capabilities"]["limits"],
                            &["max_context_window_tokens", "max_prompt_tokens"],
                        )
                    }),
                max_output: positive_token_limit(
                    m,
                    &["max_output_tokens", "max_completion_tokens"],
                )
                .or_else(|| positive_token_limit(&m["limit"], &["output"]))
                .or_else(|| {
                    positive_token_limit(&m["capabilities"]["limits"], &["max_output_tokens"])
                }),
                supports_thinking,
                thinking_levels: thinking_levels.to_vec(),
                routes: Vec::new(),
                deprecated,
                replacement,
                free: model_is_free(m),
                metadata: compact_metadata(m),
            };
            if id.eq_ignore_ascii_case("auto") {
                if upstream_auto.is_none() {
                    upstream_auto = Some(row);
                }
                continue;
            }
            // Exact-id dedupe only: a `-ultrafast` row differs from its base
            // id, so it survives as its own row.
            if out
                .iter()
                .any(|existing| existing.id.eq_ignore_ascii_case(&row.id))
            {
                continue;
            }
            out.push(row);
        }
    }
    let mut auto =
        upstream_auto.unwrap_or_else(|| fireworks_auto_model(supports_thinking, thinking_levels));
    if auto.max_output.is_none() {
        auto.max_output = Some(32_768);
    }
    auto.name = Some("Nexus Auto".to_string());
    let mut models = vec![auto];
    models.extend(out);
    models
}

/// Fetch Fireworks models: the serverless coding list first (with the
/// Bearer key), then the generic `{base}/models` list as a fallback for a
/// serverless shape change. When both fail, the first (serverless) error is
/// returned so credential rejections still classify as such, and the caller
/// falls back to the offline preset exactly as it does for other providers.
async fn fetch_fireworks_models(
    client: &reqwest::Client,
    base_url: &str,
    api_key: Option<&str>,
    supports_thinking: bool,
    thinking_levels: &[String],
) -> Result<Vec<ProviderModel>, String> {
    let mut primary_error: Option<String> = None;
    for url in [
        FIREWORKS_SERVERLESS_MODELS_URL.to_string(),
        models_url(base_url),
    ] {
        let mut req = client
            .get(&url)
            .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")));
        if let Some(key) = api_key.map(str::trim).filter(|key| !key.is_empty()) {
            req = req.header("Authorization", format!("Bearer {key}"));
        }
        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(e) => {
                if primary_error.is_none() {
                    primary_error = Some(format!("fireworks model fetch failed ({url}): {e}"));
                }
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            if primary_error.is_none() {
                primary_error = Some(format!(
                    "fireworks returned HTTP {}: {}",
                    status.as_u16(),
                    truncate(&text, 200)
                ));
            }
            continue;
        }
        let json: Value = match resp.json().await {
            Ok(json) => json,
            Err(e) => {
                if primary_error.is_none() {
                    primary_error = Some(format!("fireworks returned non-JSON: {e}"));
                }
                continue;
            }
        };
        let models = parse_fireworks_models(&json, supports_thinking, thinking_levels);
        let with_limits: Vec<_> = models
            .iter()
            .filter(|row| row.context.is_some() || row.max_output.is_some())
            .cloned()
            .collect();
        let credential = credential_fingerprint(api_key);
        let mut cache = DISCOVERED_MODELS.lock();
        cache.retain(|_, (at, _)| at.elapsed() < DISCOVERED_MODELS_TTL);
        cache.insert(
            discovered_key("fireworks", base_url, &credential),
            (Instant::now(), with_limits),
        );
        return Ok(models);
    }
    Err(primary_error.unwrap_or_else(|| "fireworks model fetch failed".to_string()))
}

/// Probe a provider's live model list. Returns `Err` on any failure so the
/// caller can fall back to the offline preset catalog.
pub async fn fetch_models(
    provider: &str,
    base_url: &str,
    api_key: Option<&str>,
) -> Result<Vec<ProviderModel>, String> {
    let provider = provider.trim().to_lowercase();
    let endpoint_host = Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase));
    let copilot_endpoint = provider == "github-copilot"
        || endpoint_host.as_deref().is_some_and(is_github_copilot_host);
    let base_url = if copilot_endpoint {
        validate_github_copilot_api_base(base_url)?
    } else {
        base_url.to_string()
    };
    let base_url = base_url.as_str();
    let (supports_thinking, thinking_levels) = match preset(&provider) {
        Some(p) => (
            p.supports_thinking,
            p.thinking_levels
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
        ),
        None => (false, Vec::new()),
    };

    let mut client_builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10));
    if copilot_endpoint || opencode_models_url(&provider).is_some() || provider == "fireworks" {
        // Credential-bearing model probes never follow a redirect to another
        // origin, so the Authorization header cannot be forwarded off-host.
        client_builder = client_builder.redirect(same_origin_redirect_policy());
    }
    let client = client_builder
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    if provider == "fireworks" {
        return fetch_fireworks_models(
            &client,
            base_url,
            api_key,
            supports_thinking,
            &thinking_levels,
        )
        .await;
    }

    let (url, req) = match provider.as_str() {
        "anthropic" => {
            let base = base_url.trim().trim_end_matches('/');
            let base = if base.ends_with("/v1/messages") {
                base.trim_end_matches("/v1/messages").trim_end_matches('/')
            } else {
                base
            };
            let url = if base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            };
            let mut req = client.get(&url);
            if let Some(key) = api_key {
                req = req.header("x-api-key", key);
            }
            req = req.header("anthropic-version", "2023-06-01");
            (url, req)
        }
        "gemini" => {
            let key = api_key.ok_or_else(|| "Gemini API key is missing".to_string())?;
            let base = base_url.trim().trim_end_matches('/');
            let url = if base.ends_with("/v1beta/models") {
                format!("{base}?key={key}")
            } else {
                format!("{base}/v1beta/models?key={key}")
            };
            let req = client.get(&url);
            (url, req)
        }
        _ => {
            // OpenCode has dedicated inference documents; other providers
            // use the `/models` path of their base URL.
            let url = opencode_models_url(&provider)
                .map(str::to_string)
                .unwrap_or_else(|| models_url(base_url));
            let mut req = client
                .get(&url)
                .header("User-Agent", format!("haru/{}", env!("CARGO_PKG_VERSION")));
            if let Some(key) = api_key {
                req = req.header("Authorization", format!("Bearer {key}"));
            }
            (url, req)
        }
    };

    let resp = req
        .send()
        .await
        .map_err(|e| format!("{provider} model fetch failed ({url}): {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!(
            "{provider} returned HTTP {}: {}",
            status.as_u16(),
            truncate(&text, 200)
        ));
    }
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("{provider} returned non-JSON: {e}"))?;

    let mut out = Vec::new();
    match provider.as_str() {
        "anthropic" | "openai" | "deepseek" | "kimi" | "kimi-code" | "glm" | "glm-coding"
        | "commandcode" | "github-copilot" | "mimo" | "grok" | "custom" | "ollama" | "lmstudio"
        | "llamacpp" => {
            if let Some(arr) = json.get("data").and_then(|d| d.as_array()) {
                for m in arr {
                    let Some(id) = m.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    // Command Code lists models from several wire formats on
                    // one endpoint and publishes no route metadata, so only
                    // the Chat Completions ones are selectable. Copilot's
                    // routes are carried on the row instead (see below), and
                    // the picker disables the ones HARU cannot run.
                    if provider == "commandcode" && !chat_compatible(m) {
                        continue;
                    }
                    let (deprecated, replacement) = model_metadata(m);
                    out.push(ProviderModel {
                        id: id.to_string(),
                        name: openai_name(m)
                            .or_else(|| m.get("name").and_then(|v| v.as_str()).map(str::to_string)),
                        context: openai_context(m).or_else(|| {
                            positive_token_limit(
                                &m["capabilities"]["limits"],
                                &["max_context_window_tokens", "max_prompt_tokens"],
                            )
                        }),
                        max_output: positive_token_limit(
                            m,
                            &["max_output_tokens", "max_completion_tokens"],
                        )
                        .or_else(|| {
                            positive_token_limit(
                                &m["capabilities"]["limits"],
                                &["max_output_tokens"],
                            )
                        }),
                        supports_thinking: copilot_reasoning_supported(&provider, m)
                            .unwrap_or(supports_thinking),
                        thinking_levels: thinking_levels.clone(),
                        routes: if provider == "github-copilot" {
                            copilot_model_routes(m)
                        } else {
                            Vec::new()
                        },
                        deprecated,
                        replacement,
                        free: model_is_free(m),
                        metadata: compact_metadata(m),
                    });
                }
            }
        }
        "opencode" | "opencode-go" => {
            // Official inference list: OpenAI's list shape with models.dev
            // metadata. Parsed by the same function as the catalog cache.
            out = parse_opencode_models(&provider, &json);
        }
        "gemini" => {
            if let Some(arr) = json.get("models").and_then(|d| d.as_array()) {
                for m in arr {
                    let Some(name) = m.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let id = name.strip_prefix("models/").unwrap_or(name).to_string();
                    let (deprecated, replacement) = model_metadata(m);
                    out.push(ProviderModel {
                        id,
                        name: m
                            .get("displayName")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                        context: openai_context(m).or_else(|| {
                            positive_token_limit(m, &["inputTokenLimit"])
                                .zip(positive_token_limit(m, &["outputTokenLimit"]))
                                .and_then(|(input, output)| input.checked_add(output))
                        }),
                        max_output: positive_token_limit(m, &["outputTokenLimit"]),
                        supports_thinking,
                        thinking_levels: thinking_levels.clone(),
                        routes: Vec::new(),
                        deprecated,
                        replacement,
                        free: model_is_free(m),
                        metadata: compact_metadata(m),
                    });
                }
            }
        }
        _ => {}
    }
    let with_limits: Vec<_> = out
        .iter()
        .filter(|row| row.context.is_some() || row.max_output.is_some())
        .cloned()
        .collect();
    let credential = credential_fingerprint(api_key);
    let mut cache = DISCOVERED_MODELS.lock();
    cache.retain(|_, (at, _)| at.elapsed() < DISCOVERED_MODELS_TTL);
    cache.insert(
        discovered_key(&provider, base_url, &credential),
        (Instant::now(), with_limits),
    );
    Ok(out)
}

/// Translate the generic thinking `mode`/`level` pair into provider-native
/// request-body parameters, merged verbatim by `haru_turn_call`.
///
/// Modes: `"off"` | `"on"`; levels: `"none"` | `"low"` | `"medium"` |
/// `"high"` | `"xhigh"` | `"max"` (toggle-style providers only use off/on).
/// Returns `None` for providers without thinking support (phi/custom).
pub fn thinking_to_params(
    provider: &str,
    mode: &str,
    level: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let off = mode == "off" || level == "off";
    let mut map = serde_json::Map::new();
    match provider.trim().to_lowercase().as_str() {
        "openai" | "opencode-go" | "opencode" | "commandcode" | "kimi-code" | "github-copilot"
        | "fireworks" => {
            let effort = if off {
                "none"
            } else {
                match level {
                    "none" | "low" | "medium" | "high" | "xhigh" | "max" => level,
                    _ => "medium",
                }
            };
            map.insert("reasoning_effort".to_string(), serde_json::json!(effort));
            Some(map)
        }
        "anthropic" => {
            if off {
                return Some(map);
            }
            let budget = match level {
                "low" => 4096,
                "high" => 16384,
                _ => 8192,
            };
            map.insert(
                "thinking".to_string(),
                serde_json::json!({ "type": "enabled", "budget_tokens": budget }),
            );
            Some(map)
        }
        "gemini" => {
            let level = if off {
                "none"
            } else if matches!(level, "none" | "low" | "medium" | "high") {
                level
            } else {
                "medium"
            };
            map.insert(
                "thinkingConfig".to_string(),
                serde_json::json!({ "thinkingLevel": level }),
            );
            Some(map)
        }
        "deepseek" => {
            if off {
                map.insert(
                    "thinking".to_string(),
                    serde_json::json!({ "type": "disabled" }),
                );
            } else {
                map.insert(
                    "thinking".to_string(),
                    serde_json::json!({ "type": "enabled" }),
                );
                let effort = match level {
                    "none" | "low" => "low",
                    "max" => "max",
                    _ => "high",
                };
                map.insert("reasoning_effort".to_string(), serde_json::json!(effort));
            }
            Some(map)
        }
        "kimi" | "glm" | "glm-coding" | "mimo" | "grok" => {
            map.insert(
                "thinking".to_string(),
                serde_json::json!(if off { "off" } else { "on" }),
            );
            Some(map)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- official OpenCode documents (fixtures from the published shapes) ---

    fn zen_list() -> Value {
        serde_json::json!({
            "object": "list",
            "data": [
                {
                    "id": "zen-chat-dual",
                    "object": "model",
                    "name": "Zen Chat Dual",
                    "type": "chat",
                    "limit": { "context": 200_000, "output": 32_000 },
                    "cost": {
                        "text": {
                            "input": { "price": 0 },
                            "output": { "price": 0 }
                        }
                    },
                    "capabilities": {
                        "reasoning": { "supported": true, "effort": ["low", "high"] }
                    },
                    "api": {
                        "chat-completions": {
                            "base_url": "https://opencode.ai/inference/openai/v1"
                        },
                        "messages": {
                            "base_url": "https://opencode.ai/inference/anthropic/v1"
                        }
                    },
                    "recommended_api": "chat-completions"
                },
                {
                    "id": "zen-responses",
                    "name": "Zen Responses",
                    "type": "chat",
                    "status": "beta",
                    "capabilities": { "reasoning": { "toggle": true } },
                    "api": {
                        "responses": {
                            "base_url": "https://opencode.ai/inference/openai/v1"
                        }
                    }
                },
                {
                    "id": "zen-decision",
                    "type": "decision",
                    "api": { "systemone": {} }
                },
                {
                    "id": "zen-retired",
                    "type": "chat",
                    "status": "deprecated",
                    "api": { "chat-completions": {} }
                }
            ]
        })
    }

    fn go_list() -> Value {
        serde_json::json!({
            "object": "list",
            "data": [
                {
                    "id": "go-chat",
                    "name": "Go Chat",
                    "type": "chat",
                    "limit": { "context": 1_000_000, "output": 384_000 },
                    "capabilities": {
                        "reasoning": { "supported": true, "effort": ["low", "high", "max"] }
                    },
                    "api": {
                        "chat-completions": {
                            "base_url": "https://opencode.ai/inference/go/openai/v1"
                        },
                        "messages": {
                            "base_url": "https://opencode.ai/inference/go/anthropic/v1"
                        }
                    },
                    "recommended_api": "chat-completions",
                    "go": { "monthly_usage": { "go": 15 } }
                },
                {
                    "id": "go-responses",
                    "name": "Go Responses",
                    "type": "chat",
                    "cost": {
                        "text": {
                            "input": { "price": 1.5 },
                            "output": { "price": 3 }
                        }
                    },
                    "api": {
                        "responses": {
                            "base_url": "https://opencode.ai/inference/go/openai/v1"
                        }
                    }
                },
                {
                    "id": "iceman-contributor-free",
                    "name": "Iceman Contributor Free",
                    "type": "chat",
                    "capabilities": { "reasoning": { "supported": true } },
                    "limit": { "context": 262_144, "output": 131_072 },
                    "cost": {
                        "text": {
                            "input": { "price": 0 },
                            "output": { "price": 0 }
                        }
                    },
                    "api": {
                        "chat-completions": {
                            "base_url": "https://opencode.ai/inference/go/openai/v1",
                            "compatibility": { "reasoning_field": "reasoning_details" }
                        }
                    },
                    "recommended_api": "chat-completions",
                    "go": {
                        "monthly_usage": null,
                        "training": true,
                        "zdr": false,
                        "limited_regions": false
                    }
                },
                {
                    "id": "muse-ember-1.1-free",
                    "name": "Muse Ember 1.1 Free",
                    "type": "chat",
                    "modalities": {
                        "input": ["text", "image/png"],
                        "output": ["text"]
                    },
                    "capabilities": {
                        "tools": { "supported": true },
                        "reasoning": {
                            "supported": true,
                            "effort": ["minimal", "low", "medium", "high", "xhigh", "max"]
                        }
                    },
                    "limit": { "context": 1_048_576, "output": 270_000 },
                    "cost": {
                        "text": {
                            "input": { "price": 0 },
                            "output": { "price": 0 }
                        }
                    },
                    "api": {
                        "responses": {
                            "base_url": "https://opencode.ai/inference/go/openai/v1"
                        }
                    },
                    "recommended_api": "responses",
                    "go": {
                        "monthly_usage": { "go": 60 },
                        "training": false,
                        "zdr": false,
                        "limited_regions": true
                    }
                }
            ]
        })
    }

    fn console_list() -> Value {
        serde_json::json!({
            "opencode": {
                "id": "opencode",
                "name": "Acme / OpenCode",
                "models": {
                    "zen-chat-dual": {
                        "id": "zen-chat-dual",
                        "type": "chat",
                        "name": "Zen Chat Dual (workspace)",
                        "limit": { "context": 210_000 },
                        "api": {
                            "chat-completions": {
                                "base_url": "https://opencode.ai/inference/openai/v1"
                            }
                        }
                    }
                }
            },
            "opencode-go": {
                "id": "opencode-go",
                "name": "Acme / OpenCode Go",
                "models": {
                    "go-chat": {
                        "id": "go-chat",
                        "type": "chat",
                        "api": {
                            "chat-completions": {
                                "base_url": "https://opencode.ai/inference/go/openai/v1"
                            }
                        }
                    }
                }
            },
            "console-openai": {
                "id": "console-openai",
                "models": {
                    "gpt-5": { "id": "gpt-5", "type": "chat" }
                }
            }
        })
    }

    #[test]
    fn official_lists_are_provider_scoped() {
        assert_eq!(
            opencode_models_url("opencode"),
            Some(OPENCODE_ZEN_MODELS_URL)
        );
        assert_eq!(
            opencode_models_url("opencode-go"),
            Some(OPENCODE_GO_MODELS_URL)
        );
        assert_eq!(opencode_models_url("openai"), None);
        assert_ne!(OPENCODE_ZEN_MODELS_URL, OPENCODE_GO_MODELS_URL);
        assert_ne!(OPENCODE_ZEN_MODELS_URL, OPENCODE_CONSOLE_MODELS_URL);
        assert_ne!(OPENCODE_GO_MODELS_URL, OPENCODE_CONSOLE_MODELS_URL);
    }

    #[test]
    fn inference_metadata_comes_from_the_official_shape() {
        let rows = parse_opencode_models("opencode", &zen_list());
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert!(ids.contains(&"zen-chat-dual"));
        assert!(ids.contains(&"zen-responses"));
        assert!(
            !ids.contains(&"zen-decision"),
            "decision models are not chat models"
        );
        assert!(
            !ids.contains(&"zen-retired"),
            "retired rows are never offered"
        );

        let dual = rows.iter().find(|row| row.id == "zen-chat-dual").unwrap();
        assert_eq!(dual.context, Some(200_000));
        assert_eq!(dual.max_output, Some(32_000));
        assert_eq!(dual.free, Some(true));
        assert_eq!(dual.thinking_levels, vec!["low", "high"]);
        assert_eq!(dual.preferred_route().unwrap().api, "chat-completions");

        let responses = rows.iter().find(|row| row.id == "zen-responses").unwrap();
        assert_eq!(responses.thinking_levels, vec!["off", "on"]);
        assert_eq!(responses.preferred_route().unwrap().api, "responses");
        assert_eq!(responses.free, None, "no cost metadata is not 'free'");
        assert_eq!(
            responses.metadata.as_ref().unwrap().availability.as_deref(),
            Some("beta"),
            "the status marker is kept as availability metadata"
        );
    }

    #[test]
    fn go_and_zen_routes_never_cross_inference_families() {
        let go = parse_opencode_models("opencode-go", &go_list());
        let chat = go.iter().find(|row| row.id == "go-chat").unwrap();
        assert!(chat.routes.iter().all(|route| route
            .base_url
            .as_deref()
            .and_then(opencode_base_family)
            == Some("opencode-go")));
        assert_eq!(
            chat.route("messages").unwrap().base_url.as_deref(),
            Some("https://opencode.ai/inference/go/anthropic/v1")
        );
        assert_eq!(chat.thinking_levels, vec!["low", "high", "max"]);

        // iceman-contributor-free: no effort list, and a route-specific
        // reasoning field that must survive parsing.
        let iceman = go
            .iter()
            .find(|row| row.id == "iceman-contributor-free")
            .unwrap();
        assert!(iceman.supports_thinking);
        assert!(
            iceman.thinking_levels.is_empty(),
            "no effort list and no toggle: nothing is invented"
        );
        assert_eq!(iceman.context, Some(262_144));
        assert_eq!(iceman.max_output, Some(131_072));
        assert_eq!(iceman.free, Some(true));
        assert_eq!(
            iceman.reasoning_field(),
            Some("reasoning_details"),
            "compatibility.reasoning_field is retained per route"
        );

        // Go policy metadata: subscription, training, retention and regions.
        let muse = go
            .iter()
            .find(|row| row.id == "muse-ember-1.1-free")
            .unwrap();
        let metadata = muse.metadata.as_ref().expect("policy metadata");
        let go_policy = metadata.go.as_ref().expect("go policy");
        assert_eq!(go_policy.training, Some(false));
        assert_eq!(go_policy.zdr, Some(false), "zdr is the retention flag");
        assert_eq!(go_policy.limited_regions, Some(true));
        assert_eq!(
            go_policy
                .monthly_usage
                .as_ref()
                .and_then(|usage| usage.get("go"))
                .and_then(Value::as_u64),
            Some(60),
            "subscription usage is kept per plan"
        );
        assert!(metadata.cost.is_some());
        assert!(metadata.capabilities.is_some());
        assert!(metadata.modalities.is_some());
        assert_eq!(muse.preferred_route().unwrap().api, "responses");
        assert_eq!(
            muse.preferred_route().unwrap().base_url.as_deref(),
            Some("https://opencode.ai/inference/go/openai/v1")
        );

        let zen = parse_opencode_models("opencode", &zen_list());
        let dual = zen.iter().find(|row| row.id == "zen-chat-dual").unwrap();
        assert!(dual.routes.iter().all(|route| route
            .base_url
            .as_deref()
            .and_then(opencode_base_family)
            == Some("opencode")));

        // A mismatched route is dropped, never re-homed to the other provider.
        let mixed = serde_json::json!({
            "data": [{
                "id": "mixed",
                "type": "chat",
                "api": {
                    "chat-completions": {
                        "base_url": "https://opencode.ai/inference/go/openai/v1"
                    },
                    "messages": {
                        "base_url": "https://opencode.ai/inference/anthropic/v1"
                    }
                }
            }]
        });
        let rows = parse_opencode_models("opencode", &mixed);
        assert_eq!(rows[0].routes.len(), 1);
        assert_eq!(rows[0].routes[0].api, "messages");
    }

    #[test]
    fn console_rows_stay_under_their_own_provider() {
        let console = parse_opencode_console(&console_list());
        assert!(console
            .iter()
            .all(|(provider, _)| provider == "opencode" || provider == "opencode-go"));
        assert!(
            console.iter().all(|(_, row)| row.id != "gpt-5"),
            "a workspace connection is not an OpenCode provider"
        );

        let zen = console_models_for("opencode", &console);
        assert_eq!(zen.len(), 1);
        assert_eq!(zen[0].id, "zen-chat-dual");
        assert_eq!(zen[0].context, Some(210_000));

        assert!(
            console_models_for("opencode-go", &console).is_empty(),
            "the Console list never decides Go; Go is authorized by its own key"
        );
        assert!(console_entitles("opencode"));
        assert!(!console_entitles("opencode-go"));
    }

    #[test]
    fn the_catalog_cache_is_per_provider_and_credential() {
        let mut cache = OpencodeCatalogCache::default();
        let now = Instant::now();
        let model = |id: &str| ProviderModel {
            id: id.to_string(),
            name: None,
            context: None,
            max_output: None,
            supports_thinking: false,
            thinking_levels: Vec::new(),
            routes: Vec::new(),
            deprecated: false,
            replacement: None,
            free: None,
            metadata: None,
        };
        let go_key = credential_fingerprint(Some("go-key"));
        cache.store(
            "opencode",
            &go_key,
            vec![model("zen")],
            Some("\"v1\"".to_string()),
            None,
            now,
        );
        assert_eq!(cache.fresh("opencode", &go_key, now).unwrap()[0].id, "zen");
        assert!(
            cache.fresh("opencode-go", &go_key, now).is_none(),
            "a Zen list is never served for Go"
        );
        assert!(
            cache
                .fresh("opencode", &credential_fingerprint(Some("other-key")), now)
                .is_none(),
            "a new key must not inherit the previous key's list"
        );
        assert!(cache
            .fresh("opencode", &go_key, now + OPENCODE_CATALOG_TTL)
            .is_none());
        assert!(cache
            .stale("opencode", now + OPENCODE_CATALOG_TTL)
            .is_some());
        assert!(cache
            .stale("opencode", now + OPENCODE_CATALOG_STALE_TTL)
            .is_none());

        let (etag, last_modified) = cache.validators("opencode", &go_key);
        assert_eq!(etag.as_deref(), Some("\"v1\""));
        assert!(last_modified.is_none());
        assert!(cache.validators("opencode", "anonymous").0.is_none());

        // A 304 only refreshes the timestamp.
        cache.touch("opencode", now + OPENCODE_CATALOG_TTL);
        assert!(cache
            .fresh("opencode", &go_key, now + OPENCODE_CATALOG_TTL)
            .is_some());

        cache.remove("opencode");
        assert!(cache.stale("opencode", now).is_none());
    }

    #[test]
    fn the_credential_fingerprint_is_not_the_key() {
        let key = "oc_sk_test_secret_value";
        let fingerprint = credential_fingerprint(Some(key));
        assert_ne!(fingerprint, key);
        assert!(!fingerprint.contains(key));
        assert!(!fingerprint.contains("oc_sk"));
        assert_eq!(fingerprint.len(), 64, "SHA-256 hex");
        assert_eq!(fingerprint, credential_fingerprint(Some(key)));
        assert_ne!(fingerprint, credential_fingerprint(Some("oc_sk_other")));
        assert_eq!(credential_fingerprint(None), "anonymous");
        assert_eq!(credential_fingerprint(Some("  ")), "anonymous");
    }

    #[test]
    fn preferred_route_prefers_chat_then_responses() {
        let routes = vec![
            ModelRoute::new("messages", None),
            ModelRoute::new("responses", None),
        ];
        assert_eq!(preferred_route(&routes).unwrap().api, "responses");

        let routes = vec![
            ModelRoute::new("messages", None),
            ModelRoute::new("responses", None),
            ModelRoute::new("chat-completions", None),
        ];
        assert_eq!(preferred_route(&routes).unwrap().api, "chat-completions");

        let routes = vec![ModelRoute::new("generate-content", None)];
        let only = preferred_route(&routes).unwrap();
        assert_eq!(only.api, "generate-content");
        assert!(!only.supported, "unknown routes are not runnable");
    }

    #[test]
    fn model_routes_reads_per_route_base_urls() {
        let model = serde_json::json!({
            "api": {
                "responses": { "base_url": "https://opencode.ai/inference/go/openai/v1" },
                "messages": { "base_url": "https://opencode.ai/inference/go/anthropic/v1" }
            }
        });
        let routes = model_routes(&model);
        assert_eq!(routes.len(), 2);
        let responses = routes.iter().find(|r| r.api == "responses").unwrap();
        assert_eq!(
            responses.base_url.as_deref(),
            Some("https://opencode.ai/inference/go/openai/v1")
        );
        assert!(responses.supported);
        assert!(
            routes
                .iter()
                .find(|r| r.api == "messages")
                .unwrap()
                .supported
        );

        // A document with only a recommendation still yields one route.
        let routes = model_routes(&serde_json::json!({ "recommended_api": "responses" }));
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].api, "responses");
        assert!(routes[0].base_url.is_none());

        // compatibility.reasoning_field is per route and is not guessed when
        // the payload omits it.
        assert!(ModelRoute::new("chat-completions", None)
            .reasoning_field
            .is_none());
        let with_compat = model_routes(&serde_json::json!({
            "api": {
                "chat-completions": {
                    "compatibility": { "reasoning_field": "reasoning_details" }
                }
            }
        }));
        assert_eq!(
            with_compat[0].reasoning_field.as_deref(),
            Some("reasoning_details")
        );
        assert_eq!(
            cached_reasoning_field("no-such-provider", None, "any-model"),
            None,
            "a cold cache never invents a reasoning field"
        );
    }

    #[test]
    fn model_metadata_reads_status_and_replacement() {
        let retired = serde_json::json!({
            "status": "deprecated",
            "metadata": { "replacement": "new-model" }
        });
        assert_eq!(
            model_metadata(&retired),
            (true, Some("new-model".to_string()))
        );
        let flagged = serde_json::json!({ "deprecated": true });
        assert_eq!(model_metadata(&flagged), (true, None));
        let live = serde_json::json!({ "status": "beta" });
        assert_eq!(model_metadata(&live), (false, None));
    }

    #[test]
    fn a_zero_base_price_with_a_paid_override_is_not_free() {
        let free = serde_json::json!({
            "cost": {
                "text": {
                    "input": { "price": 0, "cache": { "read": 0 } },
                    "output": { "price": 0 }
                }
            }
        });
        assert_eq!(model_is_free(&free), Some(true));
        let override_paid = serde_json::json!({
            "cost": {
                "text": {
                    "input": { "price": 0 },
                    "output": {
                        "price": 0,
                        "overrides": [{ "when": { "context": { "gt": 1000 } }, "price": 2 }]
                    }
                }
            }
        });
        assert_eq!(model_is_free(&override_paid), Some(false));
        assert_eq!(model_is_free(&serde_json::json!({ "id": "no-cost" })), None);
    }

    #[test]
    fn offline_presets_carry_no_static_model_policy() {
        // Only the official documents decide what is offered. The offline
        // fallback keeps its full list instead of pinning per-model fixes.
        let opencode = preset("opencode").unwrap();
        assert!(opencode.models.iter().any(|id| *id == "qwen3.6-plus-free"));
        let go = preset("opencode-go").unwrap();
        assert!(go.models.iter().any(|id| *id == "hy3"));
        assert!(go.models.iter().any(|id| *id == "cat-jam-free"));
    }

    #[test]
    fn coding_plans_are_distinct_from_vendor_pay_as_you_go_providers() {
        let moonshot = preset("kimi").unwrap();
        let kimi_code = preset("kimi-code").unwrap();
        assert_ne!(moonshot.base_url, kimi_code.base_url);
        assert!(kimi_code.base_url.contains("api.kimi.com/coding"));

        let general_glm = preset("glm").unwrap();
        let glm_coding = preset("glm-coding").unwrap();
        assert_ne!(general_glm.base_url, glm_coding.base_url);
        assert!(glm_coding.base_url.contains("/api/coding/"));

        assert!(preset("commandcode")
            .unwrap()
            .base_url
            .ends_with("/provider/v1"));
        assert!(preset("github-copilot")
            .unwrap()
            .base_url
            .contains("githubcopilot.com"));
    }

    #[test]
    fn fireworks_preset_is_the_inference_api_with_auto_default() {
        assert_eq!(
            FIREWORKS_SERVERLESS_MODELS_URL,
            "https://api.fireworks.ai/v1/serverless/models?use_cases=coding"
        );
        let fw = preset("fireworks").unwrap();
        assert_eq!(fw.base_url, "https://api.fireworks.ai/inference/v1");
        assert_eq!(fw.default_model, "auto");
        assert_eq!(
            fw.models,
            vec![
                "auto",
                "glm-latest",
                "kimi-latest",
                "deepseek-v4p1-flash-1017-ultrafast"
            ]
        );
        let effort = thinking_to_params("fireworks", "on", "high").unwrap();
        assert_eq!(
            effort.get("reasoning_effort").and_then(Value::as_str),
            Some("high")
        );
    }

    #[test]
    fn fireworks_serverless_list_parses_leniently_and_always_prepends_auto() {
        let supports_thinking = true;
        let levels = vec!["low".to_string(), "medium".to_string(), "high".to_string()];
        let json = serde_json::json!({
            "models": [
                {
                    "id": "glm-latest",
                    "name": "GLM Latest",
                    "context_window": 200_000,
                    "cost": { "price": 0 }
                },
                { "name": "kimi-latest" },
                { "id": "glm-latest", "name": "a later duplicate loses" },
                { "id": 123 },
                { "unrelated": true },
                "plain-string-model",
                {
                    "id": "deepseek-v4p1-flash-1017-ultrafast",
                    "name": "DeepSeek V4.1 Flash (Nexus Ultrafast)"
                }
            ]
        });
        let rows = parse_fireworks_models(&json, supports_thinking, &levels);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "auto",
                "glm-latest",
                "kimi-latest",
                "plain-string-model",
                "deepseek-v4p1-flash-1017-ultrafast"
            ]
        );
        // The ultrafast serving mode survives intact, after `auto`.
        let ultrafast_idx = ids
            .iter()
            .position(|id| *id == "deepseek-v4p1-flash-1017-ultrafast")
            .unwrap();
        assert!(ultrafast_idx > 0, "ultrafast sorts after auto");
        let ultrafast = rows
            .iter()
            .find(|row| row.id == "deepseek-v4p1-flash-1017-ultrafast")
            .unwrap();
        assert_eq!(
            ultrafast.name.as_deref(),
            Some("DeepSeek V4.1 Flash (Nexus Ultrafast)")
        );
        assert_eq!(rows[0].name.as_deref(), Some("Nexus Auto"));
        assert_eq!(
            rows[0].max_output,
            Some(32_768),
            "auto reserves a reasoning budget instead of the 4k fallback"
        );
        assert_eq!(
            rows[0].free, None,
            "synthesized auto carries no price claim"
        );

        let glm = rows.iter().find(|row| row.id == "glm-latest").unwrap();
        assert_eq!(glm.name.as_deref(), Some("GLM Latest"));
        assert_eq!(glm.context, Some(200_000));
        assert_eq!(glm.free, Some(true), "explicit zero price in the payload");

        let kimi = rows.iter().find(|row| row.id == "kimi-latest").unwrap();
        assert_eq!(
            kimi.free, None,
            "no cost in the payload is unknown, never free"
        );

        // `-ultrafast` is a distinct serving-mode row, not a duplicate of
        // its base id (short or full `accounts/…` form): all survive intact.
        let modes = serde_json::json!({
            "models": [
                { "id": "deepseek-v4p1-flash-1017" },
                { "id": "deepseek-v4p1-flash-1017-ultrafast" },
                { "id": "accounts/fireworks/models/deepseek-v4p1-flash-ultrafast" }
            ]
        });
        let rows = parse_fireworks_models(&modes, supports_thinking, &levels);
        let mode_ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            mode_ids,
            vec![
                "auto",
                "deepseek-v4p1-flash-1017",
                "deepseek-v4p1-flash-1017-ultrafast",
                "accounts/fireworks/models/deepseek-v4p1-flash-ultrafast"
            ]
        );

        // The `data` shape parses too, and a published `auto` row is kept
        // exactly once, first, under the Nexus Auto name.
        let data_shape = serde_json::json!({
            "data": [
                { "id": "glm-latest" },
                { "id": "auto", "name": "Router" }
            ]
        });
        let rows = parse_fireworks_models(&data_shape, supports_thinking, &levels);
        assert_eq!(rows.iter().filter(|row| row.id == "auto").count(), 1);
        assert_eq!(rows[0].id, "auto");
        assert_eq!(rows[0].name.as_deref(), Some("Nexus Auto"));
        assert_eq!(
            rows[0].max_output,
            Some(32_768),
            "a published auto row without a limit still gets the reasoning budget"
        );
        assert_eq!(rows[1].id, "glm-latest");

        // A bare array parses, and an empty payload still yields `auto`.
        let bare = parse_fireworks_models(
            &serde_json::json!([{ "id": "glm-latest" }]),
            supports_thinking,
            &levels,
        );
        assert_eq!(bare[0].id, "auto");
        assert_eq!(bare[1].id, "glm-latest");
        let empty = parse_fireworks_models(&serde_json::json!({}), supports_thinking, &levels);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].id, "auto");
    }

    #[test]
    fn copilot_api_base_accepts_only_official_https_origins() {
        for host in GITHUB_COPILOT_API_HOSTS {
            assert_eq!(
                validate_github_copilot_api_base(&format!("https://{host}")),
                Ok(format!("https://{host}"))
            );
            assert_eq!(
                validate_github_copilot_api_base(&format!("https://{host}/")),
                Ok(format!("https://{host}"))
            );
        }
        assert_eq!(
            validate_github_copilot_api_base("https://API.GITHUBCOPILOT.COM:443"),
            Ok("https://api.githubcopilot.com".to_string())
        );
    }

    #[test]
    fn copilot_api_base_rejects_spoofed_or_malformed_values() {
        for raw in [
            "",
            "http://api.githubcopilot.com",
            "ftp://api.githubcopilot.com",
            "https://api.githubcopilot.com.evil.test",
            "https://api.githubcopilot.com@evil.test",
            "https://user:pass@api.githubcopilot.com",
            "https://api.githubcopilot.com:444",
            "https://api.githubcopilot.com/path",
            "https://api.githubcopilot.com//",
            "https://api.githubcopilot.com?x=1",
            "https://api.githubcopilot.com#fragment",
            "https://api.individual.githubcopilot.com.evil.test",
            "https://api.business.githubcopilot.com:8443",
            "https://evil.test/?api.githubcopilot.com",
            "https://api.githubcopilot.com.",
            "https://[::1]",
        ] {
            assert!(
                validate_github_copilot_api_base(raw).is_err(),
                "{raw} must be rejected"
            );
        }
    }

    #[test]
    fn redirects_are_only_followed_within_the_same_origin() {
        let base = Url::parse("https://api.githubcopilot.com").unwrap();
        assert!(same_origin(
            &base,
            &Url::parse("https://api.githubcopilot.com/v1").unwrap()
        ));
        assert!(same_origin(
            &Url::parse("https://api.githubcopilot.com:443").unwrap(),
            &Url::parse("https://api.githubcopilot.com/next").unwrap()
        ));
        assert!(!same_origin(
            &base,
            &Url::parse("https://evil.test").unwrap()
        ));
        assert!(!same_origin(
            &base,
            &Url::parse("http://api.githubcopilot.com").unwrap()
        ));
        assert!(!same_origin(
            &base,
            &Url::parse("https://api.githubcopilot.com:444").unwrap()
        ));
        assert!(!same_origin(
            &base,
            &Url::parse("https://api.business.githubcopilot.com").unwrap()
        ));
    }

    #[test]
    fn copilot_routes_keep_every_advertised_wire_api() {
        let chat = serde_json::json!({
            "id": "gpt-4.1",
            "supported_endpoints": ["/chat/completions"]
        });
        let messages = serde_json::json!({
            "id": "claude-sonnet-4.6",
            "supported_endpoints": ["/v1/messages"]
        });
        let responses = serde_json::json!({
            "id": "gpt-5.3-codex",
            "supported_endpoints": ["/responses"]
        });
        let dual = serde_json::json!({
            "id": "both",
            "supported_endpoints": ["/chat/completions", "/responses"]
        });
        assert_eq!(copilot_model_routes(&chat)[0].api, "chat-completions");
        assert_eq!(copilot_model_routes(&messages)[0].api, "messages");
        assert_eq!(copilot_model_routes(&responses)[0].api, "responses");
        assert_eq!(
            preferred_route(&copilot_model_routes(&dual)).unwrap().api,
            "chat-completions"
        );
        // Command Code still needs the Chat Completions gate.
        assert!(chat_compatible(&chat));
        assert!(!chat_compatible(&messages));
        assert!(!chat_compatible(&responses));
        // A payload that omits the field stays selectable rather than hiding
        // every model on an upstream shape change.
        assert!(chat_compatible(&serde_json::json!({ "id": "legacy" })));
        assert!(copilot_model_routes(&serde_json::json!({ "id": "legacy" })).is_empty());
    }

    #[test]
    fn discovered_model_limits_are_scoped_to_the_saved_endpoint() {
        let base = "http://localhost:39783/v1";
        let other = "http://localhost:39784/v1";
        let model = ProviderModel {
            id: "test-context-model".to_string(),
            name: None,
            context: Some(16_384),
            max_output: Some(2_048),
            supports_thinking: false,
            thinking_levels: Vec::new(),
            routes: Vec::new(),
            deprecated: false,
            replacement: None,
            free: None,
            metadata: None,
        };
        DISCOVERED_MODELS.lock().insert(
            discovered_key("custom", base, &stored_credential_fingerprint("custom")),
            (Instant::now(), vec![model]),
        );

        let endpoint = format!("{base}/chat/completions");
        let found = crate::agent::context::ModelContext::resolve(
            Some("custom"),
            "test-context-model",
            Some(&endpoint),
        );
        let missing = crate::agent::context::ModelContext::resolve(
            Some("custom"),
            "test-context-model",
            Some(other),
        );
        assert_eq!((found.window, found.max_output), (16_384, 2_048));
        assert!(!found.estimated);
        assert!(missing.estimated);
    }
}
