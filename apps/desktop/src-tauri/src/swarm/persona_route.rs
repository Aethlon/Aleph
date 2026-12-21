//! Provider-qualified model routing for delegated workers.
//!
//! Two inputs are resolved here:
//!
//! - The Settings → Agent "Delegated tasks" assignments, stored in
//!   `persona_models` as role -> `{ provider, model }` (legacy bare model ids
//!   are still accepted). Only an explicit supervised `delegate_task` kind is
//!   mapped, and an unresolved/ambiguous/blocked assignment leaves the parent
//!   session's model in place.
//! - An explicit per-call selection (`provider`/`model` on `delegate` or
//!   `delegate_task`, or on a Code Mode swarm item). It applies to every kind,
//!   wins over the role assignment, and is strict: an unknown or blocked
//!   selection is an error, never a silent fallback.
//!
//! This module is deliberately separate from the harness and run loop.
//!
//! Safety rules:
//! - a model is never sent to a provider chosen from a bare model id when more
//!   than one available provider exposes that id;
//! - the provider's credential must exist, contain a key, and be available;
//! - the model must be the provider's stored model, a preset model, or a model
//!   the provider discovery cache has already seen;
//! - the helper returns only provider/model strings, never an endpoint or key.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use lazy_static::lazy_static;
use serde_json::Value;

/// How long the schema hint reuses one sweep of the provider store. Schema
/// building runs several times per turn; a provider change appears within a
/// couple of seconds instead of costing a DB sweep per call.
const MODEL_CHOICES_TTL: Duration = Duration::from_secs(2);

/// Upper bound for the choices carried by one schema hint.
const MODEL_CHOICE_HINT_MAX: usize = 12;

lazy_static! {
    static ref MODEL_CHOICES_MEMO: parking_lot::Mutex<Option<(Instant, Vec<String>)>> =
        parking_lot::Mutex::new(None);
}

/// Explicit per-worker model selection passed by the main agent
/// (`delegate`/`delegate_task` arguments or a Code Mode swarm item).
///
/// Blank strings mean "not set". Unlike a role assignment, an explicit
/// selection is a constraint: when it cannot be resolved the caller gets an
/// error instead of a silent fallback to the parent model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelSelection {
    pub provider: Option<String>,
    pub model: Option<String>,
}

impl ModelSelection {
    pub fn from_args(provider: Option<&str>, model: Option<&str>) -> Self {
        Self {
            provider: provider
                .map(str::trim)
                .filter(|provider| !provider.is_empty())
                .map(|provider| provider.to_ascii_lowercase()),
            model: model
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .map(str::to_string),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.provider.is_none() && self.model.is_none()
    }
}

/// Resolution of one explicit [`ModelSelection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSelectionOutcome {
    /// Neither `provider` nor `model` was passed: keep the existing routing.
    NotRequested,
    Routed(PersonaRoute),
    /// The named (or inferred) provider is unavailable or has no usable key.
    Blocked {
        provider: String,
    },
    /// A bare model id is exposed by more than one available provider.
    Ambiguous {
        model: String,
    },
    UnknownProvider {
        provider: String,
    },
    /// The model is not known for the named provider (or any provider when no
    /// provider was passed).
    UnknownModel {
        provider: Option<String>,
        model: String,
    },
    /// A provider was named without a model and it has no selected model.
    ProviderNeedsModel {
        provider: String,
    },
}

impl ModelSelectionOutcome {
    /// Human/model-facing explanation for a selection that could not be routed.
    pub fn message(&self) -> String {
        match self {
            Self::NotRequested => String::new(),
            Self::Routed(route) => format!("{}:{}", route.provider, route.model),
            Self::Blocked { provider } => format!(
                "provider '{provider}' is not available (blocked, missing a key, or it failed its \
                 last check); pick another provider or run a provider test in Settings → Providers"
            ),
            Self::Ambiguous { model } => format!(
                "model '{model}' is provided by more than one provider; pass 'provider' explicitly \
                 to pick one"
            ),
            Self::UnknownProvider { provider } => {
                format!("provider '{provider}' is not configured on this device")
            }
            Self::UnknownModel {
                provider: Some(provider),
                model,
            } => format!(
                "model '{model}' is not configured for provider '{provider}'; check the model list \
                 in Settings → Providers"
            ),
            Self::UnknownModel {
                provider: None,
                model,
            } => format!("model '{model}' is not configured on any available provider"),
            Self::ProviderNeedsModel { provider } => {
                format!("provider '{provider}' has no selected model; pass 'model' explicitly")
            }
        }
    }
}

/// One stored role assignment. `provider` is absent for legacy values and for
/// the default/unset sentinel; `model` is empty for "use the parent model".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaAssignment {
    pub provider: Option<String>,
    pub model: String,
}

/// The subset of a provider credential this module needs. It deliberately does
/// not carry the API key or any endpoint data beyond the discovery cache key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSnapshot {
    pub provider: String,
    pub selected_model: Option<String>,
    pub available: bool,
    pub has_key: bool,
    pub known_models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaRoute {
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonaRouteOutcome {
    Routed(PersonaRoute),
    /// The provider exists but its credential is missing/unavailable.
    Blocked {
        provider: String,
    },
    /// A bare legacy model id is exposed by more than one available provider.
    Ambiguous {
        model: String,
    },
    /// No provider/model pair could be verified.
    Missing,
    /// The role is empty or the kind has no applied role.
    NotApplied,
}

impl PersonaRouteOutcome {
    /// Human/model-facing explanation for an assignment that did not route.
    pub fn message(&self) -> String {
        match self {
            Self::Routed(route) => format!("{}:{}", route.provider, route.model),
            Self::Blocked { provider } => format!(
                "provider '{provider}' is not available (blocked, missing a key, or it failed its \
                 last check)"
            ),
            Self::Ambiguous { model } => format!(
                "model '{model}' is provided by more than one provider; set the provider explicitly"
            ),
            Self::Missing => "no configured provider exposes that model".to_string(),
            Self::NotApplied => "no model is assigned".to_string(),
        }
    }
}

/// The exact normalized supervised kinds this release applies.
///
/// `read`, `knowledge`, `plan` and the synchronous `delegate` tool are
/// intentionally absent: they keep the parent session's model. `bug` maps to
/// its own `bug` role so the Bug Hunter sub-agent and Crew member can be
/// routed independently of the coder/verifier/reviewer roles.
pub fn role_for_kind(kind: &str) -> Option<&'static str> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "edit" | "create" => Some("coder"),
        "verify" => Some("verifier"),
        "pr" => Some("reviewer"),
        "research" => Some("research"),
        "bug" => Some("bug"),
        _ => None,
    }
}

fn parse_assignment(value: &Value) -> Option<PersonaAssignment> {
    match value {
        Value::String(model) => Some(PersonaAssignment {
            provider: None,
            model: model.trim().to_string(),
        }),
        Value::Object(map) => {
            let model = map.get("model").and_then(Value::as_str)?.trim().to_string();
            let provider = map
                .get("provider")
                .and_then(Value::as_str)
                .map(|provider| provider.trim().to_ascii_lowercase())
                .filter(|provider| !provider.is_empty());
            Some(PersonaAssignment { provider, model })
        }
        _ => None,
    }
}

fn parse_persona_models(raw: Option<&str>) -> HashMap<String, PersonaAssignment> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return HashMap::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return HashMap::new();
    };
    let Some(map) = value.as_object() else {
        return HashMap::new();
    };
    map.iter()
        .filter_map(|(role, value)| {
            parse_assignment(value).map(|assignment| (role.trim().to_ascii_lowercase(), assignment))
        })
        .collect()
}

fn model_is_known(snapshot: &ProviderSnapshot, model: &str) -> bool {
    snapshot
        .selected_model
        .as_deref()
        .is_some_and(|selected| selected.eq_ignore_ascii_case(model))
        || snapshot
            .known_models
            .iter()
            .any(|known| known.eq_ignore_ascii_case(model))
}

/// Pure resolver used both at runtime and by the fixtures.
///
/// Explicit `provider` wins over a bare model id. For a legacy bare id, only a
/// single available provider match is routed; two or more matches are refused
/// rather than guessed.
pub fn resolve_assignment(
    assignment: &PersonaAssignment,
    providers: &[ProviderSnapshot],
) -> PersonaRouteOutcome {
    let model = assignment.model.trim();
    if model.is_empty() {
        return PersonaRouteOutcome::NotApplied;
    }

    if let Some(provider) = assignment.provider.as_deref() {
        let Some(snapshot) = providers
            .iter()
            .find(|snapshot| snapshot.provider.eq_ignore_ascii_case(provider))
        else {
            return PersonaRouteOutcome::Missing;
        };
        if !snapshot.has_key || !snapshot.available {
            return PersonaRouteOutcome::Blocked {
                provider: snapshot.provider.clone(),
            };
        }
        if !model_is_known(snapshot, model) {
            return PersonaRouteOutcome::Missing;
        }
        return PersonaRouteOutcome::Routed(PersonaRoute {
            provider: snapshot.provider.clone(),
            model: model.to_string(),
        });
    }

    let matches: Vec<&ProviderSnapshot> = providers
        .iter()
        .filter(|snapshot| {
            snapshot.available && snapshot.has_key && model_is_known(snapshot, model)
        })
        .collect();
    if matches.len() == 1 {
        let snapshot = matches[0];
        return PersonaRouteOutcome::Routed(PersonaRoute {
            provider: snapshot.provider.clone(),
            model: model.to_string(),
        });
    }
    if matches.len() > 1 {
        return PersonaRouteOutcome::Ambiguous {
            model: model.to_string(),
        };
    }
    if let Some(blocked) = providers
        .iter()
        .find(|snapshot| model_is_known(snapshot, model))
    {
        return PersonaRouteOutcome::Blocked {
            provider: blocked.provider.clone(),
        };
    }
    PersonaRouteOutcome::Missing
}

/// Resolve an explicit per-worker selection against provider snapshots.
///
/// Explicit `provider` wins over a bare model id, exactly like a role
/// assignment. With only a provider, its selected model is used; with neither,
/// the caller keeps its default routing ([`ModelSelectionOutcome::NotRequested`]).
pub fn resolve_selection(
    selection: &ModelSelection,
    providers: &[ProviderSnapshot],
) -> ModelSelectionOutcome {
    if selection.is_empty() {
        return ModelSelectionOutcome::NotRequested;
    }

    if let Some(provider) = selection.provider.as_deref() {
        let Some(snapshot) = providers
            .iter()
            .find(|snapshot| snapshot.provider.eq_ignore_ascii_case(provider))
        else {
            return ModelSelectionOutcome::UnknownProvider {
                provider: provider.to_string(),
            };
        };
        if !snapshot.has_key || !snapshot.available {
            return ModelSelectionOutcome::Blocked {
                provider: snapshot.provider.clone(),
            };
        }
        let model = match selection.model.as_deref() {
            Some(model) => model.to_string(),
            None => match snapshot
                .selected_model
                .as_deref()
                .map(str::trim)
                .filter(|model| !model.is_empty())
            {
                Some(model) => model.to_string(),
                None => {
                    return ModelSelectionOutcome::ProviderNeedsModel {
                        provider: snapshot.provider.clone(),
                    }
                }
            },
        };
        if !model_is_known(snapshot, &model) {
            return ModelSelectionOutcome::UnknownModel {
                provider: Some(snapshot.provider.clone()),
                model,
            };
        }
        return ModelSelectionOutcome::Routed(PersonaRoute {
            provider: snapshot.provider.clone(),
            model,
        });
    }

    let model = selection
        .model
        .clone()
        .expect("a non-empty selection without a provider has a model");
    let matches: Vec<&ProviderSnapshot> = providers
        .iter()
        .filter(|snapshot| {
            snapshot.available && snapshot.has_key && model_is_known(snapshot, &model)
        })
        .collect();
    if matches.len() == 1 {
        let snapshot = matches[0];
        return ModelSelectionOutcome::Routed(PersonaRoute {
            provider: snapshot.provider.clone(),
            model,
        });
    }
    if matches.len() > 1 {
        return ModelSelectionOutcome::Ambiguous { model };
    }
    if let Some(blocked) = providers
        .iter()
        .find(|snapshot| model_is_known(snapshot, &model))
    {
        return ModelSelectionOutcome::Blocked {
            provider: blocked.provider.clone(),
        };
    }
    ModelSelectionOutcome::UnknownModel {
        provider: None,
        model,
    }
}

/// Explicit selection wins over the role assignment; the role assignment wins
/// over the parent session's model. Kept pure so the priority is testable.
pub fn effective_route(
    explicit: Option<PersonaRoute>,
    persona: Option<PersonaRoute>,
) -> Option<PersonaRoute> {
    explicit.or(persona)
}

fn snapshot_for(provider: &str, candidate_model: &str) -> Option<ProviderSnapshot> {
    let credential = crate::provider_store::get_credential(provider)?;
    let preset = crate::provider_models::preset(provider);
    let base_url = credential
        .base_url
        .clone()
        .or_else(|| preset.as_ref().map(|preset| preset.base_url.clone()))
        .unwrap_or_default();

    let mut known_models: Vec<String> = preset
        .as_ref()
        .map(|preset| {
            preset
                .models
                .iter()
                .map(|model| (*model).to_string())
                .collect()
        })
        .unwrap_or_default();
    if let Some(preset) = preset.as_ref() {
        if !preset.default_model.trim().is_empty() {
            known_models.push(preset.default_model.to_string());
        }
    }
    if !candidate_model.trim().is_empty()
        && (crate::provider_models::cached_discovered_model(provider, &base_url, candidate_model)
            .is_some()
            || crate::provider_models::cached_opencode_model(provider, candidate_model).is_some())
    {
        known_models.push(candidate_model.to_string());
    }
    known_models.sort();
    known_models.dedup();

    Some(ProviderSnapshot {
        provider: credential.provider.clone(),
        selected_model: credential.model,
        available: credential.availability.is_available(),
        has_key: credential
            .api_key
            .as_deref()
            .is_some_and(|key| !key.trim().is_empty()),
        known_models,
    })
}

fn provider_snapshots(
    candidate_model: &str,
    explicit_provider: Option<&str>,
) -> Vec<ProviderSnapshot> {
    let mut snapshots = Vec::new();
    let mut seen = HashSet::new();
    for preset in crate::provider_models::presets() {
        seen.insert(preset.id.clone());
        if let Some(snapshot) = snapshot_for(&preset.id, candidate_model) {
            snapshots.push(snapshot);
        }
    }
    if let Some(provider) = explicit_provider
        .map(str::trim)
        .filter(|provider| !provider.is_empty())
        .map(|provider| provider.to_ascii_lowercase())
    {
        if !seen.contains(&provider) {
            if let Some(snapshot) = snapshot_for(&provider, candidate_model) {
                snapshots.push(snapshot);
            }
        }
    }
    snapshots
}

/// Resolve one role assignment from a persisted `persona_models` value.
///
/// `Ok(None)` means the role has no assignment (or an empty model) and the
/// caller keeps its default routing. `Err` means the role *is* assigned but the
/// assignment cannot be verified; a caller that owns an explicit surface (Bug
/// Hunter setup) reports it instead of silently running another model.
pub fn resolve_role_route_with(
    raw_persona_models: Option<&str>,
    role: &str,
    providers: &[ProviderSnapshot],
) -> Result<Option<PersonaRoute>, String> {
    let role = role.trim().to_ascii_lowercase();
    if role.is_empty() {
        return Ok(None);
    }
    let assignments = parse_persona_models(raw_persona_models);
    let Some(assignment) = assignments.get(&role) else {
        return Ok(None);
    };
    match resolve_assignment(assignment, providers) {
        PersonaRouteOutcome::Routed(route) => Ok(Some(route)),
        PersonaRouteOutcome::NotApplied => Ok(None),
        outcome => Err(format!(
            "The '{role}' role model assignment ({}) cannot be used: {}.",
            assignment.model.trim(),
            outcome.message()
        )),
    }
}

/// [`resolve_role_route_with`] against the live config and provider store.
pub fn resolve_role_route(role: &str) -> Result<Option<PersonaRoute>, String> {
    let config = crate::config::load();
    let assignments = parse_persona_models(config.persona_models.as_deref());
    let role_key = role.trim().to_ascii_lowercase();
    let Some(assignment) = assignments.get(&role_key) else {
        return Ok(None);
    };
    let snapshots = provider_snapshots(&assignment.model, assignment.provider.as_deref());
    resolve_role_route_with(config.persona_models.as_deref(), role, &snapshots)
}

/// Resolve the applied assignment for a supervised kind.
///
/// Returns `None` for every unmapped/unavailable/ambiguous case; the caller must
/// then keep the parent session's provider/model. A configured assignment that
/// cannot be used is logged as a warning (never a silent fallback). This
/// function never touches the main harness, the run loop, or sync `delegate`.
pub fn route_for_kind(kind: &str) -> Option<PersonaRoute> {
    let role = role_for_kind(kind)?;
    match resolve_role_route(role) {
        Ok(route) => route,
        Err(error) => {
            tracing::warn!(
                kind = kind.trim(),
                role,
                %error,
                "persona route assignment could not be used; keeping parent session model"
            );
            None
        }
    }
}

/// Resolve an explicit per-worker selection at runtime.
///
/// `Ok(None)` means the caller did not ask for a model and must keep its
/// existing routing. An explicit request that cannot be verified is an error,
/// never a silent fallback: the main agent (or the user) asked for that model.
pub fn resolve_selection_for_tool(
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<Option<PersonaRoute>, String> {
    let selection = ModelSelection::from_args(provider, model);
    if selection.is_empty() {
        return Ok(None);
    }
    // An explicit provider needs only its own snapshot; a bare model has to be
    // checked against every provider to detect ambiguity.
    let snapshots = match selection.provider.as_deref() {
        Some(provider) => snapshot_for(provider, selection.model.as_deref().unwrap_or(""))
            .into_iter()
            .collect(),
        None => provider_snapshots(selection.model.as_deref().unwrap_or(""), None),
    };
    match resolve_selection(&selection, &snapshots) {
        ModelSelectionOutcome::Routed(route) => Ok(Some(route)),
        outcome => Err(outcome.message()),
    }
}

/// Compact `provider:model` choices from configured providers, selected model
/// first and each provider's catalogue after it.
pub fn model_choices(providers: &[ProviderSnapshot], limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let mut choices = Vec::new();
    let mut seen = HashSet::new();
    for snapshot in providers
        .iter()
        .filter(|snapshot| snapshot.available && snapshot.has_key)
    {
        let mut models: Vec<&str> = snapshot
            .selected_model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .into_iter()
            .collect();
        models.extend(snapshot.known_models.iter().map(String::as_str));
        for model in models {
            let choice = format!("{}:{}", snapshot.provider, model);
            if seen.insert(choice.clone()) {
                choices.push(choice);
                if choices.len() >= limit {
                    return choices;
                }
            }
        }
    }
    choices
}

/// The same choices for the live configuration (empty in tests or before any
/// provider is configured).
pub fn configured_model_choices(limit: usize) -> Vec<String> {
    if crate::agent::permission_store::app_handle().is_none() {
        return Vec::new();
    }
    let providers: Vec<ProviderSnapshot> = crate::provider_models::presets()
        .iter()
        .filter_map(|preset| snapshot_for(&preset.id, ""))
        .collect();
    model_choices(&providers, limit)
}

/// One sentence for the `delegate`/`delegate_task` schema describing the
/// configured choices, or the inheritance rule when nothing is configured.
pub fn model_choices_hint(limit: usize) -> String {
    let choices = cached_model_choices(limit);
    if choices.is_empty() {
        "Omit to inherit the default worker model.".to_string()
    } else {
        format!(
            "Configured choices: {}. Omit to inherit the default worker model.",
            choices.join(", ")
        )
    }
}

/// [`configured_model_choices`] behind a short TTL so repeated schema builds
/// in one turn do not each sweep the provider store.
fn cached_model_choices(limit: usize) -> Vec<String> {
    let now = Instant::now();
    {
        let memo = MODEL_CHOICES_MEMO.lock();
        if let Some((at, choices)) = memo.as_ref() {
            if now.saturating_duration_since(*at) < MODEL_CHOICES_TTL {
                return choices.iter().take(limit).cloned().collect();
            }
        }
    }
    let choices = configured_model_choices(MODEL_CHOICE_HINT_MAX);
    let bounded: Vec<String> = choices.iter().take(limit).cloned().collect();
    *MODEL_CHOICES_MEMO.lock() = Some((now, choices));
    bounded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(
        provider: &str,
        selected_model: Option<&str>,
        available: bool,
        has_key: bool,
        known_models: &[&str],
    ) -> ProviderSnapshot {
        ProviderSnapshot {
            provider: provider.to_string(),
            selected_model: selected_model.map(str::to_string),
            available,
            has_key,
            known_models: known_models
                .iter()
                .map(|model| (*model).to_string())
                .collect(),
        }
    }

    fn assignment(provider: Option<&str>, model: &str) -> PersonaAssignment {
        PersonaAssignment {
            provider: provider.map(|provider| provider.to_string()),
            model: model.to_string(),
        }
    }

    #[test]
    fn maps_only_the_applied_supervised_kinds() {
        assert_eq!(role_for_kind("edit"), Some("coder"));
        assert_eq!(role_for_kind(" CREATE "), Some("coder"));
        assert_eq!(role_for_kind("verify"), Some("verifier"));
        assert_eq!(role_for_kind("pr"), Some("reviewer"));
        assert_eq!(role_for_kind("research"), Some("research"));
        assert_eq!(role_for_kind("bug"), Some("bug"));
        assert_eq!(role_for_kind(" BUG "), Some("bug"));
        for kind in ["read", "knowledge", "plan", "delegate", "unknown"] {
            assert_eq!(
                role_for_kind(kind),
                None,
                "{kind} must keep the parent model"
            );
        }
    }

    #[test]
    fn bug_role_assignment_routes_or_fails_loudly() {
        let providers = vec![
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &["gpt-5.6-mini"]),
            snapshot(
                "commandcode",
                Some("deepseek-v4"),
                false,
                true,
                &["deepseek-v4"],
            ),
        ];
        // Unassigned roles keep the parent/default model.
        assert_eq!(resolve_role_route_with(None, "bug", &providers), Ok(None));
        assert_eq!(
            resolve_role_route_with(
                Some(r#"{"coder":{"provider":"openai","model":"gpt-5.6-sol"}}"#),
                "bug",
                &providers
            ),
            Ok(None)
        );
        // Assigned and available: the bug role routes exactly.
        assert_eq!(
            resolve_role_route_with(
                Some(r#"{"bug":{"provider":"openai","model":"gpt-5.6-mini"}}"#),
                "bug",
                &providers
            ),
            Ok(Some(PersonaRoute {
                provider: "openai".to_string(),
                model: "gpt-5.6-mini".to_string(),
            }))
        );
        // Priority: an explicit per-call selection wins over the bug role,
        // which wins over the parent/default model.
        let bug_role = PersonaRoute {
            provider: "openai".to_string(),
            model: "gpt-5.6-mini".to_string(),
        };
        let explicit = PersonaRoute {
            provider: "openai".to_string(),
            model: "gpt-5.6-sol".to_string(),
        };
        assert_eq!(
            effective_route(Some(explicit.clone()), Some(bug_role.clone())),
            Some(explicit)
        );
        assert_eq!(
            effective_route(None, Some(bug_role.clone())),
            Some(bug_role)
        );
        assert_eq!(effective_route(None, None), None);
        // Assigned but blocked: a loud error, never a silent fallback.
        let blocked = resolve_role_route_with(
            Some(r#"{"bug":{"provider":"commandcode","model":"deepseek-v4"}}"#),
            "bug",
            &providers,
        )
        .expect_err("blocked provider must fail loudly");
        assert!(blocked.contains("commandcode"), "{blocked}");
        // Assigned but unknown: also loud.
        let unknown =
            resolve_role_route_with(Some(r#"{"bug":{"model":"nope"}}"#), "bug", &providers)
                .expect_err("unknown model must fail loudly");
        assert!(unknown.contains("nope"), "{unknown}");
        // An empty assignment is "not applied", not an error.
        assert_eq!(
            resolve_role_route_with(Some(r#"{"bug":{"model":""}}"#), "bug", &providers),
            Ok(None)
        );
    }

    #[test]
    fn explicit_provider_model_routes_even_when_the_bare_id_is_ambiguous() {
        let providers = vec![
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &["shared"]),
            snapshot(
                "anthropic",
                Some("claude-sonnet-4.5"),
                true,
                true,
                &["shared"],
            ),
        ];
        assert_eq!(
            resolve_assignment(&assignment(None, "shared"), &providers),
            PersonaRouteOutcome::Ambiguous {
                model: "shared".to_string()
            }
        );
        assert_eq!(
            resolve_assignment(&assignment(Some("anthropic"), "shared"), &providers),
            PersonaRouteOutcome::Routed(PersonaRoute {
                provider: "anthropic".to_string(),
                model: "shared".to_string(),
            })
        );
    }

    #[test]
    fn legacy_bare_id_routes_only_when_exactly_one_available_provider_matches() {
        let providers = vec![
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &[]),
            snapshot("anthropic", Some("claude-sonnet-4.5"), true, true, &[]),
        ];
        assert_eq!(
            resolve_assignment(&assignment(None, "gpt-5.6-sol"), &providers),
            PersonaRouteOutcome::Routed(PersonaRoute {
                provider: "openai".to_string(),
                model: "gpt-5.6-sol".to_string(),
            })
        );
    }

    #[test]
    fn blocked_provider_is_not_routed() {
        let providers = vec![snapshot(
            "commandcode",
            Some("deepseek/deepseek-v4.1-flash"),
            false,
            true,
            &[],
        )];
        assert_eq!(
            resolve_assignment(
                &assignment(Some("commandcode"), "deepseek/deepseek-v4.1-flash"),
                &providers
            ),
            PersonaRouteOutcome::Blocked {
                provider: "commandcode".to_string()
            }
        );
    }

    #[test]
    fn explicit_blocked_provider_does_not_fall_back_to_another_credential() {
        let providers = vec![
            snapshot("commandcode", Some("shared"), false, true, &["shared"]),
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &["shared"]),
        ];
        assert_eq!(
            resolve_assignment(&assignment(Some("commandcode"), "shared"), &providers),
            PersonaRouteOutcome::Blocked {
                provider: "commandcode".to_string()
            }
        );
    }

    #[test]
    fn explicit_unentitled_model_does_not_cross_provider_credentials() {
        let providers = vec![
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &[]),
            snapshot(
                "anthropic",
                Some("claude-sonnet-4.5"),
                true,
                true,
                &["shared"],
            ),
        ];
        assert_eq!(
            resolve_assignment(&assignment(Some("openai"), "shared"), &providers),
            PersonaRouteOutcome::Missing
        );
    }

    #[test]
    fn missing_key_is_not_routed() {
        let providers = vec![snapshot("openai", Some("gpt-5.6-sol"), true, false, &[])];
        assert_eq!(
            resolve_assignment(&assignment(Some("openai"), "gpt-5.6-sol"), &providers),
            PersonaRouteOutcome::Blocked {
                provider: "openai".to_string()
            }
        );
    }

    #[test]
    fn missing_provider_or_model_is_not_routed() {
        let providers = vec![snapshot("openai", Some("gpt-5.6-sol"), true, true, &[])];
        assert_eq!(
            resolve_assignment(&assignment(Some("anthropic"), "gpt-5.6-sol"), &providers),
            PersonaRouteOutcome::Missing
        );
        assert_eq!(
            resolve_assignment(&assignment(Some("openai"), "unknown-model"), &providers),
            PersonaRouteOutcome::Missing
        );
    }

    #[test]
    fn empty_assignment_is_not_applied() {
        let providers = vec![snapshot("openai", Some("gpt-5.6-sol"), true, true, &[])];
        assert_eq!(
            resolve_assignment(&assignment(None, ""), &providers),
            PersonaRouteOutcome::NotApplied
        );
    }

    #[test]
    fn parses_object_and_legacy_string_assignments_without_dropping_unknown_roles() {
        let parsed = parse_persona_models(Some(
            r#"{
                "coder": {"provider":"openai","model":"gpt-5.6-sol"},
                "verifier": "claude-sonnet-4.5",
                "research": {"provider":"anthropic","model":"claude-sonnet-4.5"},
                "future_role": "future-model",
                "ignored": {"model": 4}
            }"#,
        ));
        assert_eq!(
            parsed.get("coder"),
            Some(&assignment(Some("openai"), "gpt-5.6-sol"))
        );
        assert_eq!(
            parsed.get("verifier"),
            Some(&assignment(None, "claude-sonnet-4.5"))
        );
        assert_eq!(
            parsed.get("research"),
            Some(&assignment(Some("anthropic"), "claude-sonnet-4.5"))
        );
        assert_eq!(
            parsed.get("future_role"),
            Some(&assignment(None, "future-model"))
        );
        assert!(!parsed.contains_key("ignored"));
    }

    // ── explicit per-worker selection ──────────────────────────────────────

    fn selection(provider: Option<&str>, model: Option<&str>) -> ModelSelection {
        ModelSelection::from_args(provider, model)
    }

    #[test]
    fn an_explicit_provider_and_model_is_routed_exactly() {
        let providers = vec![
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &["gpt-5.6-mini"]),
            snapshot("anthropic", Some("claude-sonnet-4.5"), true, true, &[]),
        ];
        assert_eq!(
            resolve_selection(
                &selection(Some("Anthropic"), Some("claude-sonnet-4.5")),
                &providers
            ),
            ModelSelectionOutcome::Routed(PersonaRoute {
                provider: "anthropic".to_string(),
                model: "claude-sonnet-4.5".to_string(),
            })
        );
    }

    #[test]
    fn a_provider_without_a_model_uses_its_selected_model() {
        let providers = vec![snapshot("openai", Some("gpt-5.6-sol"), true, true, &[])];
        assert_eq!(
            resolve_selection(&selection(Some("openai"), None), &providers),
            ModelSelectionOutcome::Routed(PersonaRoute {
                provider: "openai".to_string(),
                model: "gpt-5.6-sol".to_string(),
            })
        );
        let no_selected = vec![snapshot("openai", None, true, true, &["gpt-5.6-sol"])];
        assert_eq!(
            resolve_selection(&selection(Some("openai"), None), &no_selected),
            ModelSelectionOutcome::ProviderNeedsModel {
                provider: "openai".to_string()
            }
        );
    }

    #[test]
    fn a_bare_explicit_model_never_guesses_a_provider() {
        let providers = vec![
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &["shared"]),
            snapshot(
                "anthropic",
                Some("claude-sonnet-4.5"),
                true,
                true,
                &["shared"],
            ),
        ];
        assert_eq!(
            resolve_selection(&selection(None, Some("shared")), &providers),
            ModelSelectionOutcome::Ambiguous {
                model: "shared".to_string()
            }
        );
        assert_eq!(
            resolve_selection(&selection(None, Some("gpt-5.6-sol")), &providers),
            ModelSelectionOutcome::Routed(PersonaRoute {
                provider: "openai".to_string(),
                model: "gpt-5.6-sol".to_string(),
            })
        );
    }

    #[test]
    fn an_explicit_selection_reports_blocked_unknown_and_empty_instead_of_falling_back() {
        let providers = vec![
            snapshot("openai", Some("gpt-5.6-sol"), true, true, &[]),
            snapshot("commandcode", Some("deepseek-v4"), false, true, &[]),
        ];
        assert_eq!(
            resolve_selection(
                &selection(Some("commandcode"), Some("deepseek-v4")),
                &providers
            ),
            ModelSelectionOutcome::Blocked {
                provider: "commandcode".to_string()
            }
        );
        assert_eq!(
            resolve_selection(&selection(Some("nope"), Some("m")), &providers),
            ModelSelectionOutcome::UnknownProvider {
                provider: "nope".to_string()
            }
        );
        assert_eq!(
            resolve_selection(&selection(Some("openai"), Some("nope")), &providers),
            ModelSelectionOutcome::UnknownModel {
                provider: Some("openai".to_string()),
                model: "nope".to_string(),
            }
        );
        assert_eq!(
            resolve_selection(&selection(None, Some("nope")), &providers),
            ModelSelectionOutcome::UnknownModel {
                provider: None,
                model: "nope".to_string(),
            }
        );
        assert_eq!(
            resolve_selection(&selection(Some("  "), Some("  ")), &providers),
            ModelSelectionOutcome::NotRequested
        );
        // Every refusal is a message the model can act on, never a route.
        for outcome in [
            ModelSelectionOutcome::Blocked {
                provider: "commandcode".to_string(),
            },
            ModelSelectionOutcome::Ambiguous {
                model: "shared".to_string(),
            },
            ModelSelectionOutcome::UnknownProvider {
                provider: "nope".to_string(),
            },
            ModelSelectionOutcome::UnknownModel {
                provider: None,
                model: "nope".to_string(),
            },
            ModelSelectionOutcome::ProviderNeedsModel {
                provider: "openai".to_string(),
            },
        ] {
            assert!(!outcome.message().is_empty(), "{outcome:?}");
        }
    }

    #[test]
    fn explicit_selection_overrides_a_role_assignment_but_never_invents_one() {
        let explicit = PersonaRoute {
            provider: "openai".to_string(),
            model: "gpt-5.6-sol".to_string(),
        };
        let persona = PersonaRoute {
            provider: "anthropic".to_string(),
            model: "claude-sonnet-4.5".to_string(),
        };
        assert_eq!(
            effective_route(Some(explicit.clone()), Some(persona.clone())),
            Some(explicit.clone())
        );
        assert_eq!(effective_route(None, Some(persona.clone())), Some(persona));
        assert_eq!(effective_route(None, None), None);
    }

    #[test]
    fn model_choices_are_available_deduplicated_and_bounded() {
        let providers = vec![
            snapshot(
                "openai",
                Some("gpt-5.6-sol"),
                true,
                true,
                &["gpt-5.6-mini", "gpt-5.6-sol"],
            ),
            snapshot("anthropic", Some("claude-sonnet-4.5"), true, false, &[]),
            snapshot("blocked", Some("m"), false, true, &[]),
        ];
        assert_eq!(
            model_choices(&providers, 10),
            vec!["openai:gpt-5.6-sol", "openai:gpt-5.6-mini"]
        );
        assert_eq!(model_choices(&providers, 1), vec!["openai:gpt-5.6-sol"]);
        assert!(model_choices(&[], 5).is_empty());
    }
}
