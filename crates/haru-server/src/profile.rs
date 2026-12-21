//! The persistent "agent user" profile for the headless server.
//!
//! The desktop already has a Vanta identity in the UI. The headless server needs
//! the same durable identity so a run can carry the user's name, tone and
//! memory scope across processes. Preferences are stored as JSON in
//! `<data>/profile.json`; there are no secrets here.
//!
//! The optional `provider`/`model` fields are provider *defaults* (names
//! only): they pin which configured catalog model the profile's runs resolve
//! to. API keys never live here — they come from the environment or the
//! encrypted model store, and neither is read from `profile.json`.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

const PROFILE_FILE: &str = "profile.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct AgentProfile {
    pub name: String,
    pub role: String,
    pub accent: String,
    pub voice: String,
    pub verbosity: String,
    pub memory_scope: String,
    /// Default provider for this profile's runs (catalog provider name, or
    /// `None` for gateway routing). Never a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Default model for this profile's runs (catalog id or wire model, or
    /// `None`). Never a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Default for AgentProfile {
    fn default() -> Self {
        Self {
            name: "Vanta".to_string(),
            role: "lead".to_string(),
            accent: "violet".to_string(),
            voice: "off".to_string(),
            verbosity: "balanced".to_string(),
            memory_scope: "project".to_string(),
            provider: None,
            model: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ProfilePatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub verbosity: Option<String>,
    #[serde(default)]
    pub memory_scope: Option<String>,
    /// Provider default (catalog provider name). `Some("")` clears it.
    #[serde(default)]
    pub provider: Option<String>,
    /// Model default (catalog id or wire model). `Some("")` clears it.
    #[serde(default)]
    pub model: Option<String>,
}

pub(crate) struct ProfileStore {
    path: PathBuf,
    profile: RwLock<AgentProfile>,
}

impl ProfileStore {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let path = data_dir.join(PROFILE_FILE);
        let profile = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<AgentProfile>(&raw).ok())
            .map(validate_profile)
            .unwrap_or_default();
        Self {
            path,
            profile: RwLock::new(profile),
        }
    }

    pub(crate) fn get(&self) -> AgentProfile {
        self.profile
            .read()
            .map(|profile| profile.clone())
            .unwrap_or_default()
    }

    /// The profile's provider defaults as `(provider, model)` catalog names,
    /// for [`crate::provider::ProviderOverride`]. Values are names only; an
    /// override naming something unconfigured is rejected at resolve time.
    pub(crate) fn provider_defaults(&self) -> (Option<String>, Option<String>) {
        let profile = self.get();
        (profile.provider, profile.model)
    }

    pub(crate) fn update(&self, patch: ProfilePatch) -> Result<AgentProfile, String> {
        let mut next = self.get();
        apply(&mut next.name, patch.name);
        apply(&mut next.role, patch.role);
        apply(&mut next.accent, patch.accent);
        apply(&mut next.voice, patch.voice);
        apply(&mut next.verbosity, patch.verbosity);
        apply(&mut next.memory_scope, patch.memory_scope);
        // Provider defaults: a present-but-empty value clears the default,
        // an absent field leaves it untouched (see `apply_provider`).
        apply_provider(&mut next.provider, patch.provider);
        apply_provider(&mut next.model, patch.model);
        if next.name.trim().is_empty() {
            return Err("name must be non-empty".to_string());
        }
        let next = validate_profile(next);
        if !matches!(next.verbosity.as_str(), "concise" | "balanced" | "detailed") {
            return Err("verbosity must be concise, balanced or detailed".to_string());
        }
        if !matches!(next.memory_scope.as_str(), "none" | "project" | "workspace") {
            return Err("memory_scope must be none, project or workspace".to_string());
        }
        persist(&self.path, &next)?;
        if let Ok(mut profile) = self.profile.write() {
            *profile = next.clone();
        }
        Ok(next)
    }
}

fn apply(target: &mut String, value: Option<String>) {
    if let Some(value) = value {
        *target = value.trim().to_string();
    }
}

/// Provider/model names are optional: `Some("")` (or whitespace) clears the
/// stored default back to `None`; `None` leaves it unchanged.
fn apply_provider(target: &mut Option<String>, value: Option<String>) {
    if let Some(value) = value {
        let value = value.trim().to_string();
        *target = if value.is_empty() { None } else { Some(value) };
    }
}

fn validate_profile(mut profile: AgentProfile) -> AgentProfile {
    profile.name = profile.name.trim().to_string();
    profile.role = profile.role.trim().to_string();
    profile.accent = profile.accent.trim().to_string();
    profile.voice = profile.voice.trim().to_string();
    profile.verbosity = profile.verbosity.trim().to_ascii_lowercase();
    profile.memory_scope = profile.memory_scope.trim().to_ascii_lowercase();
    if profile.name.is_empty() {
        profile.name = "Vanta".to_string();
    }
    if profile.role.is_empty() {
        profile.role = "lead".to_string();
    }
    if profile.accent.is_empty() {
        profile.accent = "violet".to_string();
    }
    if profile.voice.is_empty() {
        profile.voice = "off".to_string();
    }
    if profile.verbosity.is_empty() {
        profile.verbosity = "balanced".to_string();
    }
    if profile.memory_scope.is_empty() {
        profile.memory_scope = "project".to_string();
    }
    profile.provider =
        normalize_provider_name(profile.provider).map(|value| value.to_ascii_lowercase());
    profile.model = normalize_provider_name(profile.model);
    profile
}

/// Trim a provider/model name; empty becomes `None`. Provider names are
/// matched case-insensitively by the gateway, so the stored form is
/// lowercased; model ids/wire names keep their case.
fn normalize_provider_name(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn persist(path: &Path, profile: &AgentProfile) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(profile)
        .map_err(|error| format!("profile encode: {error}"))?;
    crate::production::write_private_file(path, raw.as_bytes())
        .map_err(|error| format!("profile write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("haru-profile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_profile_is_vanta() {
        let store = ProfileStore::new(&temp_dir("default"));
        let profile = store.get();
        assert_eq!(profile.name, "Vanta");
        assert_eq!(profile.role, "lead");
        assert_eq!(profile.verbosity, "balanced");
    }

    #[test]
    fn update_persists_across_reloads() {
        let dir = temp_dir("persist");
        let store = ProfileStore::new(&dir);
        let updated = store
            .update(ProfilePatch {
                name: Some("Nova".to_string()),
                verbosity: Some("concise".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(updated.name, "Nova");
        let reopened = ProfileStore::new(&dir);
        assert_eq!(reopened.get().name, "Nova");
        assert_eq!(reopened.get().verbosity, "concise");
    }

    #[test]
    fn provider_defaults_persist_and_clear() {
        let dir = temp_dir("provider");
        let store = ProfileStore::new(&dir);
        assert_eq!(store.provider_defaults(), (None, None));

        let updated = store
            .update(ProfilePatch {
                provider: Some(" Anthropic ".to_string()),
                model: Some("claude-sonnet-5".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(updated.provider.as_deref(), Some("anthropic"));
        assert_eq!(updated.model.as_deref(), Some("claude-sonnet-5"));

        let reopened = ProfileStore::new(&dir);
        assert_eq!(
            reopened.provider_defaults(),
            (
                Some("anthropic".to_string()),
                Some("claude-sonnet-5".to_string())
            )
        );

        // Present-but-empty clears the default; absent leaves it alone.
        let cleared = reopened
            .update(ProfilePatch {
                provider: Some("  ".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(cleared.provider, None);
        assert_eq!(cleared.model.as_deref(), Some("claude-sonnet-5"));

        // The persisted file holds names only — never a key-shaped field.
        let raw = std::fs::read_to_string(dir.join(PROFILE_FILE)).unwrap();
        assert!(!raw.contains("api_key"), "{raw}");
        assert!(!raw.contains("sk-"), "{raw}");
    }

    #[test]
    fn invalid_values_are_rejected() {
        let store = ProfileStore::new(&temp_dir("invalid"));
        assert!(store
            .update(ProfilePatch {
                verbosity: Some("loud".to_string()),
                ..Default::default()
            })
            .is_err());
        assert!(store
            .update(ProfilePatch {
                name: Some("   ".to_string()),
                ..Default::default()
            })
            .is_err());
        assert!(store
            .update(ProfilePatch {
                memory_scope: Some("galaxy".to_string()),
                ..Default::default()
            })
            .is_err());
    }
}
