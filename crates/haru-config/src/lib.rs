//! Shared HARU global config.
//!
//! The CLI is the first writer; the desktop reads the same file. Keeping this
//! in one crate means `haru connect` cannot drift from what the desktop loads.
//!
//! Path: `~/.haru/cli.toml` (`%USERPROFILE%\.haru\cli.toml` on Windows).
//! This is deliberately **not** `config.toml`: that file is the desktop's own
//! settings (theme, markers, legacy keys) and rewriting it from the CLI would
//! destroy them. The desktop reads `cli.toml` only to import the provider.
//! The file holds a provider API key in plaintext for the CLI-first release, so
//! it is written with owner-only permissions on Unix. The desktop imports the
//! provider into its encrypted store on startup; the CLI is the only reader of
//! the raw key.
//!
//! `~/.haru/daemon.json` is a separate, app-written file: the loopback base URL
//! and bearer token the CLI uses to reach the running desktop. It is never
//! committed and is re-issued by the app.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const CONFIG_VERSION: u32 = 1;

// -- provider presets ---------------------------------------------------------
//
// Mirrors the desktop catalog (`apps/desktop/src-tauri/src/llm/catalog.rs`) closely enough
// that a provider connected in the terminal is a provider the desktop knows.
// `endpoint` is a base URL; the harness appends `/chat/completions` unless the
// URL already names the endpoint (Anthropic's `/messages`).

pub struct ProviderPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub endpoint: &'static str,
    pub models: &'static [&'static str],
    pub key_hint: &'static str,
}

pub static PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "opencode-go",
        label: "OpenCode Go",
        endpoint: "https://opencode.ai/zen/go/v1",
        models: &[
            "deepseek-v4.1-flash",
            "deepseek-v4-pro",
            "kimi-k3",
            "glm-5.3",
            "qwen3.8-max",
        ],
        key_hint: "sk-... from opencode.ai/console/go",
    },
    ProviderPreset {
        id: "deepseek",
        label: "DeepSeek",
        endpoint: "https://api.deepseek.com",
        models: &["deepseek-v4-flash", "deepseek-v4-pro", "deepseek-chat"],
        key_hint: "sk-... from platform.deepseek.com",
    },
    ProviderPreset {
        id: "openai",
        label: "OpenAI",
        endpoint: "https://api.openai.com/v1",
        models: &["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna", "gpt-4.1"],
        key_hint: "sk-... from platform.openai.com",
    },
    ProviderPreset {
        id: "anthropic",
        label: "Anthropic",
        endpoint: "https://api.anthropic.com/v1/messages",
        models: &["claude-sonnet-5", "claude-opus-5", "claude-haiku-4-5"],
        key_hint: "sk-ant-... from console.anthropic.com",
    },
    ProviderPreset {
        id: "openrouter",
        label: "OpenRouter",
        endpoint: "https://openrouter.ai/api/v1",
        models: &[
            "anthropic/claude-sonnet-5",
            "openai/gpt-5.6-sol",
            "deepseek/deepseek-v4-pro",
        ],
        key_hint: "sk-or-... from openrouter.ai/keys",
    },
    ProviderPreset {
        id: "google",
        label: "Google Gemini",
        endpoint: "https://generativelanguage.googleapis.com/v1beta/openai",
        models: &["gemini-2.5-pro", "gemini-2.5-flash"],
        key_hint: "AIza... from aistudio.google.com",
    },
    ProviderPreset {
        id: "custom",
        label: "Custom (OpenAI-compatible)",
        endpoint: "",
        models: &[],
        key_hint: "the endpoint's API key",
    },
];

pub fn preset(id: &str) -> Option<&'static ProviderPreset> {
    let id = id.trim().to_ascii_lowercase();
    PRESETS.iter().find(|p| p.id == id)
}

// -- paths --------------------------------------------------------------------

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
    }
}

pub fn dir() -> PathBuf {
    if let Ok(custom) = std::env::var("HARU_HOME") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    home_dir().join(".haru")
}

pub fn config_path() -> PathBuf {
    dir().join("cli.toml")
}

pub fn daemon_path() -> PathBuf {
    dir().join("daemon.json")
}

pub fn ensure_dir() -> Result<PathBuf, String> {
    let dir = dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    Ok(dir)
}

// -- schema -------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalConfig {
    pub version: u32,
    pub provider: ProviderConfig,
    pub defaults: Defaults,
    pub daemon: DaemonConfig,
    pub remote: RemoteConfig,
    pub update: UpdateConfig,
    pub telemetry: TelemetryConfig,
    /// Aleph account signed in from the CLI (`haru login`). Absent in older
    /// files; the CLI falls back to the desktop daemon's account when empty.
    pub account: AccountConfig,
}

/// Default dashboard origin for the web sign-in link and CLI account checks.
pub const DEFAULT_DASHBOARD_URL: &str = "https://aleph.aethlon.xyz";

/// The CLI's Aleph account, collected from the web sign-in link.
///
/// `haru login` creates a device-link request with `client: "cli"`, the user
/// approves it in the browser, and the CLI stores the device credential the
/// dashboard hands back. The same credential authenticates the CLI to
/// device-scoped dashboard routes (`/api/cli/me`, `/api/sync/*`) with
/// `Authorization: Bearer <token>` and `x-aleph-device-id: <device_auth_id>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountConfig {
    /// Dashboard origin, e.g. `https://aleph.aethlon.xyz` (loopback allowed).
    pub dashboard_url: String,
    /// Device credential from the approved link. Empty means "not signed in".
    pub token: String,
    /// Supabase user id of the account that approved the link.
    pub user_id: String,
    /// Email snapshot of the approving account (display only).
    pub email: String,
    /// Stable id for this CLI install, sent as `device_id` on link/start.
    pub device_id: String,
    /// Device id the dashboard knows this CLI by (`x-aleph-device-id`).
    pub device_auth_id: String,
    /// Display name sent on link/start (e.g. `haru-cli on DESKTOP`).
    pub device_name: String,
    pub relay_url: String,
    pub relay_device_id: String,
    /// When the link was approved (unix ms).
    pub linked_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    /// Provider id the desktop catalog uses (`opencode-go`, `deepseek`, ...).
    pub id: String,
    pub model: String,
    pub endpoint: String,
    /// Stored in the user's profile; imported into the desktop's encrypted
    /// store on startup. `api_key_env` wins when both are set.
    pub api_key: String,
    pub api_key_env: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub dir: String,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    /// Start the loopback control server with the desktop so `haru` works
    /// without opening Settings first.
    pub auto_start: bool,
    /// Optional override; the app-written `daemon.json` wins when present.
    pub url: String,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            auto_start: true,
            url: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteConfig {
    /// A headless `haru-server` (Fly.io, a sprite, or any HTTP host). When set,
    /// `haru` runs against it instead of the desktop daemon.
    pub url: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// Release feed (`latest.json`). Empty means "no update channel".
    pub feed: String,
    /// Check at most once per day on launch.
    pub check: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            feed: String::new(),
            check: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetryConfig {
    /// Remote sync is opt-in. The CLI never sends anything unless this is true
    /// *and* the user ran `haru telemetry remote enable`.
    pub remote: bool,
    pub endpoint: String,
    /// Optional bearer token for the receiving service.
    pub token: String,
    /// Last successful sync, so a run uploads only new rows.
    pub last_sync_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonFile {
    pub base_url: String,
    pub token: String,
    pub version: String,
    pub pid: u32,
    pub started_ms: i64,
}

// -- load / save --------------------------------------------------------------

impl GlobalConfig {
    pub fn load() -> Result<Self, String> {
        let path = config_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut config: Self =
            toml::from_str(text).map_err(|e| format!("parse {}: {e}", path.display()))?;
        if config.version == 0 {
            config.version = CONFIG_VERSION;
        }
        Ok(config)
    }

    /// Load or create the file with defaults. `haru connect` uses this so the
    /// desktop has something to read on first launch.
    pub fn load_or_init() -> Result<Self, String> {
        let config = Self::load()?;
        if !config_path().exists() {
            config.save()?;
        }
        Ok(config)
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = ensure_dir()?;
        let path = dir.join("cli.toml");
        let text = toml::to_string_pretty(self).map_err(|e| format!("encode config: {e}"))?;
        atomic_write(&path, text.as_bytes())?;
        Ok(())
    }

    pub fn resolved_api_key(&self) -> Option<String> {
        if !self.provider.api_key_env.trim().is_empty() {
            if let Ok(value) = std::env::var(self.provider.api_key_env.trim()) {
                if !value.trim().is_empty() {
                    return Some(value);
                }
            }
        }
        let key = self.provider.api_key.trim();
        if key.is_empty() {
            None
        } else {
            Some(key.to_string())
        }
    }

    pub fn is_connected(&self) -> bool {
        !self.provider.id.trim().is_empty()
            && !self.provider.model.trim().is_empty()
            && self.resolved_api_key().is_some()
    }

    /// True when `haru login` has stored a CLI account credential.
    pub fn is_logged_in(&self) -> bool {
        !self.account.token.trim().is_empty() && !self.account.user_id.trim().is_empty()
    }

    /// Dashboard origin for the CLI account, defaulting to Aleph's site.
    pub fn dashboard_url(&self) -> String {
        let configured = self.account.dashboard_url.trim();
        if configured.is_empty() {
            DEFAULT_DASHBOARD_URL.to_string()
        } else {
            configured.trim_end_matches('/').to_string()
        }
    }
}

impl DaemonFile {
    pub fn load() -> Option<Self> {
        Self::load_from(&daemon_path())
    }

    pub fn save(&self) -> Result<(), String> {
        ensure_dir()?;
        self.save_to(&daemon_path())
    }

    /// Read a discovery file from any path (e.g. `background.json`).
    pub fn load_from(path: &std::path::Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        // Notepad and PowerShell's `utf8` encoding can add a BOM; a discovery
        // file that fails to parse because of three bytes is a bad failure.
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let file: Self = serde_json::from_str(text).ok()?;
        if file.base_url.trim().is_empty() || file.token.trim().is_empty() {
            return None;
        }
        Some(file)
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| format!("encode daemon: {e}"))?;
        atomic_write(path, text.as_bytes())
    }
}

/// Discovery file for the detached background task runner
/// (`haru background start`).
pub fn background_path() -> std::path::PathBuf {
    dir().join("background.json")
}

fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    // Windows rename fails when the target exists; the delete is safe because
    // the file is a single small document written by one process.
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_unique_ids_and_endpoints() {
        let mut ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort();
        let mut deduped = ids.clone();
        deduped.dedup();
        assert_eq!(ids, deduped);
        let opencode = preset("opencode-go").expect("opencode-go");
        assert_eq!(opencode.endpoint, "https://opencode.ai/zen/go/v1");
        assert!(opencode.models.contains(&"deepseek-v4.1-flash"));
        let anthropic = preset("ANTHROPIC").expect("case-insensitive");
        assert!(anthropic.endpoint.ends_with("/messages"));
    }

    #[test]
    fn default_config_is_not_connected() {
        let config = GlobalConfig::default();
        assert!(!config.is_connected());
        assert!(config.daemon.auto_start);
        assert!(!config.telemetry.remote);
    }

    #[test]
    fn toml_round_trips_the_provider_block() {
        let mut config = GlobalConfig::default();
        config.provider.id = "deepseek".into();
        config.provider.model = "deepseek-v4-flash".into();
        config.provider.endpoint = "https://api.deepseek.com".into();
        config.provider.api_key = "sk-test".into();
        let text = toml::to_string_pretty(&config).expect("encode");
        let parsed: GlobalConfig = toml::from_str(&text).expect("decode");
        assert_eq!(parsed.provider.id, "deepseek");
        assert_eq!(parsed.provider.model, "deepseek-v4-flash");
        assert_eq!(parsed.resolved_api_key().as_deref(), Some("sk-test"));
    }
}
