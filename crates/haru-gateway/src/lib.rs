//! Model catalog and routing for HARU.
//!
//! This crate is intentionally free of Tauri, HTTP and process state. The
//! desktop, CLI and headless server all resolve a model through the same
//! catalog; only the caller decides where the API key lives (environment,
//! encrypted store, or a gateway secret).

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The job a model is being chosen for. The tier is a routing hint, not a
/// capability claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Orchestrator,
    Coding,
    Search,
    Security,
    Documentation,
    Testing,
    DevOps,
    Design,
    General,
}

impl TaskKind {
    pub fn preferred_tier(self) -> ModelTier {
        match self {
            TaskKind::Orchestrator => ModelTier::Smart,
            TaskKind::Coding => ModelTier::Coding,
            TaskKind::Search => ModelTier::Search,
            TaskKind::Security => ModelTier::Security,
            TaskKind::Documentation => ModelTier::Fast,
            TaskKind::Testing => ModelTier::Coding,
            TaskKind::DevOps => ModelTier::Ops,
            TaskKind::Design => ModelTier::Design,
            TaskKind::General => ModelTier::Fast,
        }
    }

    pub fn required_capabilities(self) -> &'static [Capability] {
        // Capabilities are hard filters. Tiers carry the preference, so only
        // requirements the loop actually needs are listed here: a model must
        // be able to chat and call tools. Web search, security review and
        // design are tool/tier choices, not model features a catalog must
        // declare before the worker can run.
        match self {
            TaskKind::Documentation | TaskKind::General => &[Capability::Chat],
            _ => &[Capability::Chat, Capability::Tools],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Smart,
    Coding,
    Security,
    Design,
    Ops,
    Search,
    Fast,
}

impl ModelTier {
    /// Lower is more capable. Used only to break ties, never as a capability
    /// guarantee.
    pub fn rank(self) -> u8 {
        match self {
            ModelTier::Smart => 0,
            ModelTier::Coding => 1,
            ModelTier::Security => 2,
            ModelTier::Design => 3,
            ModelTier::Ops => 4,
            ModelTier::Search => 5,
            ModelTier::Fast => 6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Chat,
    Tools,
    Reasoning,
    Coding,
    Vision,
    LongContext,
    WebSearch,
    Security,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: String,
    pub provider: String,
    pub model: String,
    /// Base URL. The provider adapter appends its own path.
    pub endpoint: String,
    /// Name of the environment variable holding the key. The value is never
    /// stored in the catalog.
    #[serde(default)]
    pub api_key_env: Option<String>,
    pub tier: ModelTier,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    #[serde(default = "default_context_window")]
    pub context_window: u32,
    #[serde(default)]
    pub input_cost_per_mtok: f64,
    #[serde(default)]
    pub output_cost_per_mtok: f64,
}

fn default_context_window() -> u32 {
    128_000
}

/// Safe public view: no key name, no endpoint secrets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
    pub model: String,
    pub tier: ModelTier,
    pub capabilities: Vec<Capability>,
    pub context_window: u32,
    pub input_cost_per_mtok: f64,
    pub output_cost_per_mtok: f64,
}

impl From<&ModelSpec> for ModelInfo {
    fn from(spec: &ModelSpec) -> Self {
        Self {
            id: spec.id.clone(),
            provider: spec.provider.clone(),
            model: spec.model.clone(),
            tier: spec.tier,
            capabilities: spec.capabilities.clone(),
            context_window: spec.context_window,
            input_cost_per_mtok: spec.input_cost_per_mtok,
            output_cost_per_mtok: spec.output_cost_per_mtok,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelCatalog {
    #[serde(default)]
    pub models: Vec<ModelSpec>,
    #[serde(default)]
    pub default_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteRequest {
    /// Explicit model id or wire model name. Wins over every policy.
    #[serde(default)]
    pub selector: Option<String>,
    pub task: TaskKind,
    #[serde(default)]
    pub required_capabilities: Vec<Capability>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl RouteRequest {
    pub fn new(task: TaskKind) -> Self {
        Self {
            selector: None,
            task,
            required_capabilities: Vec::new(),
            exclude: Vec::new(),
        }
    }

    pub fn with_selector(mut self, selector: impl Into<String>) -> Self {
        self.selector = Some(selector.into());
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteDecision {
    pub model: ModelSpec,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl Usage {
    pub fn total_tokens(self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    pub fn cost(self, model: &ModelSpec) -> f64 {
        (self.input_tokens as f64 / 1_000_000.0) * model.input_cost_per_mtok
            + (self.output_tokens as f64 / 1_000_000.0) * model.output_cost_per_mtok
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("the model catalog is empty")]
    EmptyCatalog,
    #[error("model '{0}' is not in the catalog")]
    UnknownModel(String),
    #[error("no model satisfies task {task:?} with capabilities {required:?}")]
    NoMatchingModel {
        task: TaskKind,
        required: Vec<Capability>,
    },
    #[error("invalid model catalog: {0}")]
    InvalidCatalog(String),
}

impl ModelCatalog {
    /// Build a catalog from `HARU_MODEL_CATALOG_JSON`, or from the legacy
    /// single-provider environment (`HARU_PROVIDER_*`).
    pub fn from_env() -> Result<Self, GatewayError> {
        if let Ok(raw) = std::env::var("HARU_MODEL_CATALOG_JSON") {
            let mut catalog = Self::from_json(&raw)?;
            if catalog.default_id.is_none() {
                catalog.default_id = catalog.models.first().map(|model| model.id.clone());
            }
            return catalog.validate();
        }

        let endpoint = std::env::var("HARU_PROVIDER_ENDPOINT")
            .unwrap_or_else(|_| "https://api.openai.com/v1".to_string());
        let model =
            std::env::var("HARU_PROVIDER_MODEL").unwrap_or_else(|_| "gpt-4o-mini".to_string());
        let provider = std::env::var("HARU_PROVIDER")
            .unwrap_or_else(|_| infer_provider(&endpoint).to_string());
        let id = std::env::var("HARU_MODEL_ID").unwrap_or_else(|_| model.clone());
        let tier = match std::env::var("HARU_MODEL_TIER").ok().as_deref() {
            Some("smart") => ModelTier::Smart,
            Some("coding") => ModelTier::Coding,
            Some("security") => ModelTier::Security,
            Some("design") => ModelTier::Design,
            Some("ops") => ModelTier::Ops,
            Some("search") => ModelTier::Search,
            _ => ModelTier::Fast,
        };
        let catalog = Self {
            default_id: Some(id.clone()),
            models: vec![ModelSpec {
                id,
                provider,
                model,
                endpoint,
                api_key_env: Some("HARU_PROVIDER_KEY".to_string()),
                tier,
                capabilities: vec![
                    Capability::Chat,
                    Capability::Tools,
                    Capability::Reasoning,
                    Capability::Coding,
                ],
                context_window: default_context_window(),
                input_cost_per_mtok: 0.0,
                output_cost_per_mtok: 0.0,
            }],
        };
        catalog.validate()
    }

    pub fn from_json(raw: &str) -> Result<Self, GatewayError> {
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|error| GatewayError::InvalidCatalog(error.to_string()))?;
        let catalog = if value.is_array() {
            Self {
                models: serde_json::from_value(value)
                    .map_err(|error| GatewayError::InvalidCatalog(error.to_string()))?,
                default_id: None,
            }
        } else {
            serde_json::from_value(value)
                .map_err(|error| GatewayError::InvalidCatalog(error.to_string()))?
        };
        catalog.validate()
    }

    pub fn single(mut spec: ModelSpec) -> Self {
        if spec.capabilities.is_empty() {
            spec.capabilities = vec![Capability::Chat, Capability::Tools];
        }
        Self {
            default_id: Some(spec.id.clone()),
            models: vec![spec],
        }
    }

    pub fn validate(self) -> Result<Self, GatewayError> {
        if self.models.is_empty() {
            return Err(GatewayError::EmptyCatalog);
        }
        let mut ids = BTreeSet::new();
        for model in &self.models {
            if model.id.trim().is_empty() || model.model.trim().is_empty() {
                return Err(GatewayError::InvalidCatalog(
                    "model id and wire model must be non-empty".to_string(),
                ));
            }
            if !ids.insert(model.id.clone()) {
                return Err(GatewayError::InvalidCatalog(format!(
                    "duplicate model id '{}'",
                    model.id
                )));
            }
        }
        Ok(self)
    }

    pub fn default_model(&self) -> Option<&ModelSpec> {
        self.default_id
            .as_deref()
            .and_then(|id| self.models.iter().find(|model| model.id == id))
            .or_else(|| self.models.first())
    }

    pub fn list(&self) -> Vec<ModelInfo> {
        self.models.iter().map(ModelInfo::from).collect()
    }

    /// Explicit selectors win. Otherwise the task tier and required
    /// capabilities select the best-scoring model; cost only breaks ties.
    pub fn route(&self, request: &RouteRequest) -> Result<RouteDecision, GatewayError> {
        if let Some(selector) = request
            .selector
            .as_deref()
            .map(str::trim)
            .filter(|selector| !selector.is_empty())
        {
            let model = self
                .models
                .iter()
                .find(|model| model.id == selector || model.model == selector)
                .cloned()
                .ok_or_else(|| GatewayError::UnknownModel(selector.to_string()))?;
            return Ok(RouteDecision {
                model,
                reason: format!("explicit selector '{selector}'"),
            });
        }

        let preferred = request.task.preferred_tier();
        let mut required: Vec<Capability> = request
            .required_capabilities
            .iter()
            .copied()
            .chain(request.task.required_capabilities().iter().copied())
            .collect();
        required.sort();
        required.dedup();

        let mut best: Option<(f64, &ModelSpec)> = None;
        for model in &self.models {
            if request.exclude.iter().any(|excluded| excluded == &model.id) {
                continue;
            }
            if !required
                .iter()
                .all(|capability| model.capabilities.contains(capability))
            {
                continue;
            }
            let tier_bonus = if model.tier == preferred {
                100.0
            } else if model.tier == ModelTier::Smart {
                35.0
            } else {
                10.0
            };
            let capability_bonus = model.capabilities.len() as f64 * 2.0;
            let context_bonus = (model.context_window as f64 / 1_000_000.0).min(2.0);
            let cost_penalty = (model.input_cost_per_mtok + model.output_cost_per_mtok) * 10.0;
            let score = tier_bonus + capability_bonus + context_bonus - cost_penalty;
            if best
                .as_ref()
                .map(|(current, _)| score > *current)
                .unwrap_or(true)
            {
                best = Some((score, model));
            }
        }

        best.map(|(_, model)| RouteDecision {
            model: model.clone(),
            reason: format!(
                "best match for {:?} (tier {:?}, {} required capabilities)",
                request.task,
                preferred,
                required.len()
            ),
        })
        .ok_or(GatewayError::NoMatchingModel {
            task: request.task,
            required,
        })
    }

    /// Read the key named by the selected model from the process environment.
    /// Callers that own an encrypted store should use `api_key_env` themselves
    /// instead of this helper.
    pub fn env_key(&self, model: &ModelSpec) -> Option<String> {
        model
            .api_key_env
            .as_deref()
            .and_then(|name| std::env::var(name).ok())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }
}

fn infer_provider(endpoint: &str) -> &'static str {
    let endpoint = endpoint.to_ascii_lowercase();
    if endpoint.contains("deepseek") {
        "deepseek"
    } else if endpoint.contains("opencode.ai") && endpoint.contains("/go") {
        "opencode-go"
    } else if endpoint.contains("opencode.ai") {
        "opencode"
    } else if endpoint.contains("anthropic") {
        "anthropic"
    } else if endpoint.contains("generativelanguage") || endpoint.contains("google") {
        "gemini"
    } else if endpoint.contains("openai") {
        "openai"
    } else {
        "custom"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> ModelCatalog {
        ModelCatalog::from_json(
            r#"{
              "default_id": "vanta-smart",
              "models": [
                {
                  "id": "vanta-smart",
                  "provider": "deepseek",
                  "model": "deepseek-chat",
                  "endpoint": "https://api.deepseek.com",
                  "tier": "smart",
                  "capabilities": ["chat", "tools", "reasoning", "coding"],
                  "context_window": 128000,
                  "input_cost_per_mtok": 0.27,
                  "output_cost_per_mtok": 1.10
                },
                {
                  "id": "worker-fast",
                  "provider": "deepseek",
                  "model": "deepseek-chat",
                  "endpoint": "https://api.deepseek.com",
                  "tier": "fast",
                  "capabilities": ["chat", "tools"],
                  "context_window": 128000,
                  "input_cost_per_mtok": 0.27,
                  "output_cost_per_mtok": 1.10
                },
                {
                  "id": "orbit-search",
                  "provider": "custom",
                  "model": "search-model",
                  "endpoint": "https://search.example/v1",
                  "tier": "search",
                  "capabilities": ["chat", "tools", "web_search"],
                  "context_window": 32000,
                  "input_cost_per_mtok": 0.10,
                  "output_cost_per_mtok": 0.30
                }
              ]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn explicit_selector_wins() {
        let decision = catalog()
            .route(&RouteRequest::new(TaskKind::Coding).with_selector("worker-fast"))
            .unwrap();
        assert_eq!(decision.model.id, "worker-fast");
    }

    #[test]
    fn task_tier_routes_orchestrator_to_smart() {
        let decision = catalog()
            .route(&RouteRequest::new(TaskKind::Orchestrator))
            .unwrap();
        assert_eq!(decision.model.id, "vanta-smart");
    }

    #[test]
    fn required_capabilities_filter_models() {
        let decision = catalog()
            .route(&RouteRequest::new(TaskKind::Search))
            .unwrap();
        assert_eq!(decision.model.id, "orbit-search");
    }

    #[test]
    fn unknown_selector_is_an_error() {
        let error = catalog()
            .route(&RouteRequest::new(TaskKind::Coding).with_selector("missing"))
            .unwrap_err();
        assert!(matches!(error, GatewayError::UnknownModel(_)));
    }

    #[test]
    fn usage_cost_is_per_million_tokens() {
        let model = catalog().models[0].clone();
        let cost = Usage {
            input_tokens: 1_000_000,
            output_tokens: 500_000,
        }
        .cost(&model);
        assert!((cost - 0.82).abs() < 1e-9);
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let error = ModelCatalog::from_json(
            r#"[
              {"id":"a","provider":"p","model":"m","endpoint":"e","tier":"fast","capabilities":["chat"]},
              {"id":"a","provider":"p","model":"m","endpoint":"e","tier":"fast","capabilities":["chat"]}
            ]"#,
        )
        .unwrap_err();
        assert!(matches!(error, GatewayError::InvalidCatalog(_)));
    }
}
