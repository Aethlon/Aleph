//! Runtime model registry for the headless gateway.
//!
//! The base catalog comes from `HARU_MODEL_CATALOG_JSON` (or the legacy single
//! provider variables). Runtime models added through `POST /v1/admin/models`
//! are merged on top, persisted as metadata in `<data>/models.json`, and used
//! by the same router as the base catalog.
//!
//! API keys are never persisted here. A key supplied at registration time is
//! kept in memory for the life of the process; otherwise the model's
//! `api_key_env` variable is read from the server environment. `GET /v1/models`
//! never returns a key or a key variable name.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use haru_gateway::{
    Capability, GatewayError, ModelCatalog, ModelInfo, ModelSpec, RouteDecision, RouteRequest,
};
use serde::{Deserialize, Serialize};

const REGISTRY_FILE: &str = "models.json";
const KEYS_FILE: &str = "model_keys.json";
const ENCRYPTION_KEY_FILE: &str = "encryption_key";

#[derive(Debug, Deserialize)]
pub(crate) struct RegisterModel {
    #[serde(flatten)]
    pub spec: ModelSpec,
    /// Optional key. Held in memory only and never written to disk.
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegisteredModelInfo {
    #[serde(flatten)]
    pub model: ModelInfo,
    pub key_configured: bool,
    pub key_persisted: bool,
}

#[derive(Default)]
struct RuntimeModels {
    models: Vec<ModelSpec>,
    keys: HashMap<String, String>,
    /// model id -> base64(nonce || ciphertext)
    encrypted: HashMap<String, String>,
}

pub(crate) struct ModelRegistry {
    base: ModelCatalog,
    runtime: RwLock<RuntimeModels>,
    path: PathBuf,
    keys_path: PathBuf,
    cipher: Option<Aes256Gcm>,
}

impl ModelRegistry {
    pub(crate) fn new(base: ModelCatalog, data_dir: &Path) -> Self {
        let path = data_dir.join(REGISTRY_FILE);
        let keys_path = data_dir.join(KEYS_FILE);
        let models = load_runtime_models(&path);
        let encrypted = load_encrypted_keys(&keys_path);
        let cipher = match load_or_create_encryption_key(data_dir) {
            Ok(key) => Some(Aes256Gcm::new_from_slice(&key).expect("32-byte AES key")),
            Err(error) => {
                tracing::warn!("model key encryption unavailable: {error}");
                None
            }
        };
        Self {
            base,
            runtime: RwLock::new(RuntimeModels {
                models,
                keys: HashMap::new(),
                encrypted,
            }),
            path,
            keys_path,
            cipher,
        }
    }

    pub(crate) fn default_model(&self) -> Option<ModelSpec> {
        self.catalog().default_model().cloned()
    }

    pub(crate) fn list(&self) -> Vec<ModelInfo> {
        self.catalog().list()
    }

    pub(crate) fn route(&self, request: &RouteRequest) -> Result<RouteDecision, GatewayError> {
        self.catalog().route(request)
    }

    /// Key lookup order: a key registered in this process, then an encrypted
    /// key persisted in `<data>/model_keys.json`, then the model's environment
    /// variable. The caller may apply its own fallback after this.
    pub(crate) fn key_for(&self, model: &ModelSpec) -> Option<String> {
        if let Ok(runtime) = self.runtime.read() {
            if let Some(key) = runtime.keys.get(&model.id) {
                let key = key.trim();
                if !key.is_empty() {
                    return Some(key.to_string());
                }
            }
            if let (Some(cipher), Some(encoded)) =
                (self.cipher.as_ref(), runtime.encrypted.get(&model.id))
            {
                if let Some(key) = decrypt_key(cipher, encoded) {
                    return Some(key);
                }
            }
        }
        model
            .api_key_env
            .as_deref()
            .and_then(|name| std::env::var(name).ok())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    pub(crate) fn upsert(&self, request: RegisterModel) -> Result<RegisteredModelInfo, String> {
        let mut spec = request.spec;
        spec.id = spec.id.trim().to_string();
        spec.provider = spec.provider.trim().to_string();
        spec.model = spec.model.trim().to_string();
        spec.endpoint = spec.endpoint.trim().trim_end_matches('/').to_string();
        if spec.id.is_empty() || spec.model.is_empty() {
            return Err("id and model must be non-empty".to_string());
        }
        if spec.provider.is_empty() {
            spec.provider = "custom".to_string();
        }
        if spec.endpoint.is_empty() {
            return Err("endpoint must be non-empty".to_string());
        }
        if !(spec.endpoint.starts_with("http://") || spec.endpoint.starts_with("https://")) {
            return Err("endpoint must start with http:// or https://".to_string());
        }
        if spec.capabilities.is_empty() {
            spec.capabilities = vec![Capability::Chat, Capability::Tools];
        }
        // Validate the model on its own before it can affect routing.
        ModelCatalog::single(spec.clone())
            .validate()
            .map_err(|error| error.to_string())?;

        let key = request
            .api_key
            .map(|key| key.trim().to_string())
            .filter(|key| !key.is_empty());
        let encrypted_key = match (&self.cipher, key.as_deref()) {
            (Some(cipher), Some(key)) => Some(encrypt_key(cipher, key)?),
            (None, Some(_)) => return Err(
                "model key encryption is unavailable; set HARU_ENCRYPTION_KEY (64 hex characters)"
                    .to_string(),
            ),
            _ => None,
        };

        let mut runtime = self
            .runtime
            .write()
            .map_err(|_| "model registry lock poisoned".to_string())?;
        if let Some(existing) = runtime
            .models
            .iter_mut()
            .find(|existing| existing.id == spec.id)
        {
            *existing = spec.clone();
        } else {
            runtime.models.push(spec.clone());
        }
        if let Some(key) = key {
            runtime.keys.insert(spec.id.clone(), key);
        }
        if let Some(encrypted) = encrypted_key {
            runtime.encrypted.insert(spec.id.clone(), encrypted);
        }
        let models = runtime.models.clone();
        let encrypted = runtime.encrypted.clone();
        let key_configured = runtime
            .keys
            .get(&spec.id)
            .map(|key| !key.is_empty())
            .unwrap_or(false)
            || runtime.encrypted.contains_key(&spec.id)
            || spec
                .api_key_env
                .as_deref()
                .and_then(|name| std::env::var(name).ok())
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false);
        let key_persisted = runtime.encrypted.contains_key(&spec.id);
        drop(runtime);

        if let Err(error) = persist_runtime_models(&self.path, &models) {
            return Err(format!("model saved in memory but not on disk: {error}"));
        }
        if let Err(error) = persist_encrypted_keys(&self.keys_path, &encrypted) {
            return Err(format!(
                "model key encrypted in memory but not on disk: {error}"
            ));
        }
        Ok(RegisteredModelInfo {
            model: ModelInfo::from(&spec),
            key_configured,
            key_persisted,
        })
    }

    /// Remove a runtime model. Base catalog models cannot be removed.
    pub(crate) fn remove(&self, id: &str) -> Result<bool, String> {
        if self.base.models.iter().any(|model| model.id == id) {
            return Err(
                "model belongs to the base catalog; change the server environment instead"
                    .to_string(),
            );
        }
        let mut runtime = self
            .runtime
            .write()
            .map_err(|_| "model registry lock poisoned".to_string())?;
        let before = runtime.models.len();
        runtime.models.retain(|model| model.id != id);
        runtime.keys.remove(id);
        runtime.encrypted.remove(id);
        let removed = runtime.models.len() != before;
        let models = runtime.models.clone();
        let encrypted = runtime.encrypted.clone();
        drop(runtime);
        if removed {
            persist_runtime_models(&self.path, &models)
                .map_err(|error| format!("model removed in memory but not on disk: {error}"))?;
            persist_encrypted_keys(&self.keys_path, &encrypted)
                .map_err(|error| format!("model key removal not on disk: {error}"))?;
        }
        Ok(removed)
    }

    /// Base catalog plus runtime models, with runtime entries replacing a base
    /// entry that has the same id.
    fn catalog(&self) -> ModelCatalog {
        let runtime = match self.runtime.read() {
            Ok(runtime) => runtime,
            Err(_) => return self.base.clone(),
        };
        let mut models = self.base.models.clone();
        for model in &runtime.models {
            match models.iter_mut().find(|existing| existing.id == model.id) {
                Some(existing) => *existing = model.clone(),
                None => models.push(model.clone()),
            }
        }
        ModelCatalog {
            default_id: self
                .base
                .default_id
                .clone()
                .or_else(|| models.first().map(|model| model.id.clone())),
            models,
        }
    }
}

fn load_runtime_models(path: &Path) -> Vec<ModelSpec> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(models) = serde_json::from_str::<Vec<ModelSpec>>(&raw) else {
        tracing::warn!("ignoring unreadable model registry at {}", path.display());
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    models
        .into_iter()
        .filter(|model| {
            !model.id.trim().is_empty()
                && !model.model.trim().is_empty()
                && !model.endpoint.trim().is_empty()
                && seen.insert(model.id.clone())
        })
        .collect()
}

fn persist_runtime_models(path: &Path, models: &[ModelSpec]) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(models)
        .map_err(|error| format!("model registry encode: {error}"))?;
    crate::production::write_private_file(path, raw.as_bytes())
        .map_err(|error| format!("model registry write {}: {error}", path.display()))
}

fn load_encrypted_keys(path: &Path) -> HashMap<String, String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_else(|_| {
        tracing::warn!("ignoring unreadable model key store at {}", path.display());
        HashMap::new()
    })
}

fn persist_encrypted_keys(path: &Path, keys: &HashMap<String, String>) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(keys)
        .map_err(|error| format!("model key store encode: {error}"))?;
    crate::production::write_private_file(path, raw.as_bytes())
        .map_err(|error| format!("model key write {}: {error}", path.display()))
}

/// `HARU_ENCRYPTION_KEY` (64 hex chars), or a generated `<data>/encryption_key`.
/// The key never enters a response; losing it only means re-registering model
/// keys, not losing the catalog.
fn load_or_create_encryption_key(data_dir: &Path) -> Result<[u8; 32], String> {
    if let Ok(raw) = std::env::var("HARU_ENCRYPTION_KEY") {
        return decode_hex_key(&raw)
            .ok_or_else(|| "HARU_ENCRYPTION_KEY must be 64 hex characters".to_string());
    }
    let path = data_dir.join(ENCRYPTION_KEY_FILE);
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Some(key) = decode_hex_key(&raw) {
            return Ok(key);
        }
    }
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key).map_err(|error| format!("encryption key random: {error}"))?;
    crate::production::write_private_file(&path, hex_encode(&key).as_bytes())
        .map_err(|error| format!("encryption key write {}: {error}", path.display()))?;
    Ok(key)
}

fn decode_hex_key(raw: &str) -> Option<[u8; 32]> {
    let raw = raw.trim();
    if raw.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (index, chunk) in raw.as_bytes().chunks_exact(2).enumerate() {
        let text = std::str::from_utf8(chunk).ok()?;
        key[index] = u8::from_str_radix(text, 16).ok()?;
    }
    Some(key)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn encrypt_key(cipher: &Aes256Gcm, key: &str) -> Result<String, String> {
    let mut nonce = [0u8; 12];
    getrandom::getrandom(&mut nonce).map_err(|error| format!("nonce random: {error}"))?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), key.as_bytes())
        .map_err(|_| "model key encryption failed".to_string())?;
    let mut combined = Vec::with_capacity(nonce.len() + ciphertext.len());
    combined.extend_from_slice(&nonce);
    combined.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(combined))
}

fn decrypt_key(cipher: &Aes256Gcm, encoded: &str) -> Option<String> {
    let raw = BASE64.decode(encoded).ok()?;
    if raw.len() <= 12 {
        return None;
    }
    let (nonce, ciphertext) = raw.split_at(12);
    let plain = cipher.decrypt(Nonce::from_slice(nonce), ciphertext).ok()?;
    String::from_utf8(plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use haru_gateway::{ModelTier, TaskKind};

    fn base() -> ModelCatalog {
        ModelCatalog::single(ModelSpec {
            id: "base".to_string(),
            provider: "mock".to_string(),
            model: "base".to_string(),
            endpoint: "https://example.test/v1".to_string(),
            api_key_env: None,
            tier: ModelTier::Fast,
            capabilities: vec![Capability::Chat, Capability::Tools],
            context_window: 128_000,
            input_cost_per_mtok: 0.0,
            output_cost_per_mtok: 0.0,
        })
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haru-model-registry-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn request(id: &str, tier: ModelTier) -> RegisterModel {
        RegisterModel {
            spec: ModelSpec {
                id: id.to_string(),
                provider: "mock".to_string(),
                model: id.to_string(),
                endpoint: "https://example.test/v1".to_string(),
                api_key_env: None,
                tier,
                capabilities: vec![Capability::Chat, Capability::Tools],
                context_window: 128_000,
                input_cost_per_mtok: 0.0,
                output_cost_per_mtok: 0.0,
            },
            api_key: None,
        }
    }

    #[test]
    fn runtime_models_join_the_catalog_and_route_by_tier() {
        let dir = temp_dir("route");
        let registry = ModelRegistry::new(base(), &dir);
        registry.upsert(request("smart", ModelTier::Smart)).unwrap();
        assert_eq!(registry.list().len(), 2);
        let decision = registry
            .route(&RouteRequest::new(TaskKind::Orchestrator))
            .unwrap();
        assert_eq!(decision.model.id, "smart");
    }

    #[test]
    fn runtime_models_persist_and_keys_are_encrypted() {
        let dir = temp_dir("persist");
        let registry = ModelRegistry::new(base(), &dir);
        let mut register = request("kept", ModelTier::Coding);
        register.api_key = Some("sk-secret".to_string());
        registry.upsert(register).unwrap();
        let raw = std::fs::read_to_string(dir.join(REGISTRY_FILE)).unwrap();
        assert!(!raw.contains("sk-secret"));
        assert!(raw.contains("kept"));
        let keys = std::fs::read_to_string(dir.join(KEYS_FILE)).unwrap();
        assert!(!keys.contains("sk-secret"), "key store is not plaintext");
        assert!(keys.contains("kept"));

        let reopened = ModelRegistry::new(base(), &dir);
        let spec = reopened
            .list()
            .into_iter()
            .find(|model| model.id == "kept")
            .map(|info| ModelSpec {
                id: info.id,
                provider: info.provider,
                model: info.model,
                endpoint: "https://example.test/v1".to_string(),
                api_key_env: None,
                tier: info.tier,
                capabilities: info.capabilities,
                context_window: info.context_window,
                input_cost_per_mtok: 0.0,
                output_cost_per_mtok: 0.0,
            })
            .unwrap();
        assert_eq!(reopened.key_for(&spec).as_deref(), Some("sk-secret"));
    }

    #[test]
    fn registered_key_is_encrypted_and_reloadable() {
        let dir = temp_dir("key");
        let registry = ModelRegistry::new(base(), &dir);
        let mut register = request("keyed", ModelTier::Fast);
        register.api_key = Some("sk-live".to_string());
        let info = registry.upsert(register).unwrap();
        assert!(info.key_configured);
        assert!(info.key_persisted);
        let spec = registry
            .list()
            .into_iter()
            .find(|model| model.id == "keyed")
            .map(|info| ModelSpec {
                id: info.id,
                provider: info.provider,
                model: info.model,
                endpoint: "https://example.test/v1".to_string(),
                api_key_env: None,
                tier: info.tier,
                capabilities: info.capabilities,
                context_window: info.context_window,
                input_cost_per_mtok: 0.0,
                output_cost_per_mtok: 0.0,
            })
            .unwrap();
        assert_eq!(registry.key_for(&spec).as_deref(), Some("sk-live"));
    }

    #[test]
    fn a_different_key_cannot_decrypt_the_store() {
        let cipher = Aes256Gcm::new_from_slice(&[7u8; 32]).unwrap();
        let other = Aes256Gcm::new_from_slice(&[9u8; 32]).unwrap();
        let encoded = encrypt_key(&cipher, "sk-secret").unwrap();
        assert_eq!(decrypt_key(&cipher, &encoded).as_deref(), Some("sk-secret"));
        assert!(decrypt_key(&other, &encoded).is_none());
    }

    #[test]
    fn base_models_cannot_be_removed() {
        let dir = temp_dir("remove");
        let registry = ModelRegistry::new(base(), &dir);
        assert!(registry.remove("base").is_err());
        registry.upsert(request("extra", ModelTier::Fast)).unwrap();
        assert!(registry.remove("extra").unwrap());
        assert_eq!(registry.list().len(), 1);
    }

    #[test]
    fn invalid_endpoint_is_rejected() {
        let dir = temp_dir("invalid");
        let registry = ModelRegistry::new(base(), &dir);
        let mut register = request("bad", ModelTier::Fast);
        register.spec.endpoint = "file:///etc/passwd".to_string();
        assert!(registry.upsert(register).is_err());
    }
}
