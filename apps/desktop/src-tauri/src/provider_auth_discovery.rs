//! Read-only discovery of provider credentials that already live on this
//! computer, plus the explicit import the first-run screen's "Use" action runs.
//!
//! First-run onboarding should reuse a login that is already there instead of
//! asking for everything again. Discovery only *reports* sources: it never
//! returns an API key, token or file contents. Environment keys are reported by
//! presence alone, and third-party CLI homes (`~/.claude`, `~/.codex`, ...) are
//! detection-only - HARU does not read or copy their tokens.
//!
//! Everything is bounded: a fixed candidate list, at most one small file per
//! candidate, a hard entry cap, and canonicalized paths that must stay inside
//! the home directory, so a symlink cannot walk the scanner out of home.
//! Missing files, oversized files and permission errors are ignored.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::provider_store::commands::provider_set;

/// Hard cap on returned entries (env + ecosystem + CLI homes).
pub const MAX_ENTRIES: usize = 32;
/// No candidate file larger than this is read.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
/// Longest provider/config token copied into a label.
const MAX_LABEL_TOKEN: usize = 48;

pub const HARU_CLI_CONFIG: &str = ".haru/cli.toml";

/// OpenCode keeps auth beside its data. Older layouts and `XDG_*` overrides
/// move it, so a few home-relative spellings are checked; the first readable
/// one wins per entry id.
pub const OPENCODE_AUTH_PATHS: &[&str] = &[
    ".local/share/opencode/auth.json",
    ".config/opencode/auth.json",
    ".opencode/auth.json",
];

/// OpenCode's global config file. It is read for provider *names* only.
pub const OPENCODE_CONFIG_PATHS: &[&str] = &[
    ".config/opencode/opencode.json",
    ".config/opencode/opencode.jsonc",
    ".config/opencode/config.json",
    ".opencode/opencode.json",
];

struct EnvCandidate {
    key: &'static str,
    provider: &'static str,
    label: &'static str,
}

/// Presence-only environment keys, in display order. The value is never read
/// into an entry; `import_plan` is the only place that resolves it, on an
/// explicit "Use".
const ENV_CANDIDATES: &[EnvCandidate] = &[
    EnvCandidate {
        key: "OPENAI_API_KEY",
        provider: "openai",
        label: "OpenAI",
    },
    EnvCandidate {
        key: "ANTHROPIC_API_KEY",
        provider: "anthropic",
        label: "Anthropic",
    },
    EnvCandidate {
        key: "GEMINI_API_KEY",
        provider: "gemini",
        label: "Google Gemini",
    },
    EnvCandidate {
        key: "GOOGLE_API_KEY",
        provider: "gemini",
        label: "Google Gemini",
    },
    EnvCandidate {
        key: "DEEPSEEK_API_KEY",
        provider: "deepseek",
        label: "DeepSeek",
    },
    EnvCandidate {
        key: "OPENROUTER_API_KEY",
        provider: "openrouter",
        label: "OpenRouter",
    },
    EnvCandidate {
        key: "XAI_API_KEY",
        provider: "grok",
        label: "xAI Grok",
    },
];

struct CliHomeCandidate {
    /// Home-relative files/directories; any one existing is enough.
    paths: &'static [&'static str],
    provider: &'static str,
    label: &'static str,
    /// Provider card the person should use instead of a token copy.
    card: &'static str,
}

/// Third-party CLI homes: detection only. Their auth files are deliberately
/// not opened - the hint points at the provider card instead.
const CLI_HOMES: &[CliHomeCandidate] = &[
    CliHomeCandidate {
        paths: &[".claude", ".claude.json"],
        provider: "anthropic",
        label: "Claude Code",
        card: "Claude",
    },
    CliHomeCandidate {
        paths: &[".codex"],
        provider: "openai",
        label: "Codex",
        card: "OpenAI",
    },
    CliHomeCandidate {
        paths: &[".hermes"],
        provider: "hermes",
        label: "Hermes",
        card: "Hermes",
    },
    CliHomeCandidate {
        paths: &[".gemini"],
        provider: "gemini",
        label: "Gemini CLI",
        card: "Gemini",
    },
    CliHomeCandidate {
        paths: &[".grok"],
        provider: "grok",
        label: "Grok CLI",
        card: "Grok",
    },
];

/// One source the first-run screen can show. It carries no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredProviderSource {
    /// Stable id the UI sends back to [`provider_import_existing`].
    pub id: String,
    /// HARU provider id this source maps to.
    pub provider: String,
    pub label: String,
    /// `env`, `haru_cli`, `opencode_auth`, `opencode_config` or `cli_home`.
    pub source_kind: String,
    /// Display only: `~/...` for files, `$NAME` for environment keys.
    pub source_path: String,
    /// True when "Use" can import it. Detection-only sources are false.
    pub usable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What one explicit import did. Never carries the credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderImportResult {
    pub provider: String,
    pub imported: bool,
    pub message: String,
}

// -- bounded, home-confined reads ---------------------------------------------

/// Canonicalized containment: the resolved path must still be under home, so
/// a symlink inside home cannot point the scanner at an arbitrary file.
fn read_bounded(home: &Path, rel: &str, max: u64) -> Option<String> {
    let home = home.canonicalize().ok()?;
    let path = home.join(rel);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let resolved = path.canonicalize().ok()?;
    if !resolved.starts_with(&home) {
        return None;
    }
    std::fs::read_to_string(resolved).ok()
}

fn exists_bounded(home: &Path, rel: &str) -> bool {
    let Ok(home) = home.canonicalize() else {
        return false;
    };
    let path = home.join(rel);
    let Ok(resolved) = path.canonicalize() else {
        return false;
    };
    resolved.starts_with(&home)
}

fn display_path(rel: &str) -> String {
    format!("~/{}", rel.trim_start_matches('/'))
}

/// A provider/config name is display text: keep it short and to safe
/// characters so a hostile file cannot inject markup or control characters.
fn sanitize_token(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if out.len() >= MAX_LABEL_TOKEN {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

// -- scanners -----------------------------------------------------------------

fn scan_env(env: &dyn Fn(&str) -> Option<String>, out: &mut Vec<DiscoveredProviderSource>) {
    let mut reported: Vec<&str> = Vec::new();
    for candidate in ENV_CANDIDATES {
        if out.len() >= MAX_ENTRIES {
            return;
        }
        if reported.contains(&candidate.provider) {
            continue;
        }
        let present = env(candidate.key)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        if !present {
            continue;
        }
        reported.push(candidate.provider);
        out.push(DiscoveredProviderSource {
            id: format!("env:{}", candidate.key),
            provider: candidate.provider.to_string(),
            label: format!("{} API key", candidate.label),
            source_kind: "env".to_string(),
            source_path: format!("${}", candidate.key),
            usable: true,
            reason: None,
        });
    }
}

/// The flat `[provider]` table HARU's CLI writes. This is a tiny reader, not a
/// TOML parser: keys, model, endpoint and the two key fields only.
#[derive(Debug, Default, PartialEq, Eq)]
struct CliProviderTable {
    id: String,
    model: String,
    endpoint: String,
    api_key_present: bool,
    api_key_env: String,
}

fn parse_cli_provider(text: &str) -> CliProviderTable {
    let mut table = CliProviderTable::default();
    let mut in_provider = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_provider = line == "[provider]";
            continue;
        }
        if !in_provider {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = parse_toml_string(value.trim());
        match key.trim() {
            "id" => table.id = value,
            "model" => table.model = value,
            "endpoint" => table.endpoint = value,
            "api_key" => table.api_key_present = !value.trim().is_empty(),
            "api_key_env" => table.api_key_env = value,
            _ => {}
        }
    }
    table
}

/// One TOML basic string. The file is written by `toml::to_string_pretty`, so a
/// quoted value is the normal case; a bare value is read defensively.
fn parse_toml_string(raw: &str) -> String {
    let raw = raw.trim();
    let Some(rest) = raw.strip_prefix('"') else {
        return raw.split('#').next().unwrap_or(raw).trim().to_string();
    };
    let body = rest.strip_suffix('"').unwrap_or(rest);
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn scan_haru_cli(
    home: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    out: &mut Vec<DiscoveredProviderSource>,
) {
    if out.len() >= MAX_ENTRIES {
        return;
    }
    let Some(text) = read_bounded(home, HARU_CLI_CONFIG, MAX_FILE_BYTES) else {
        return;
    };
    let table = parse_cli_provider(&text);
    let provider = sanitize_token(&table.id);
    if provider.is_empty() {
        return;
    }
    let env_key_present = !table.api_key_env.trim().is_empty()
        && env(table.api_key_env.trim())
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
    let usable = table.api_key_present || env_key_present;
    out.push(DiscoveredProviderSource {
        id: "haru-cli".to_string(),
        provider: provider.clone(),
        label: format!("HARU CLI · {provider}"),
        source_kind: "haru_cli".to_string(),
        source_path: display_path(HARU_CLI_CONFIG),
        usable,
        reason: (!usable).then(|| "No API key in the CLI config".to_string()),
    });
}

fn scan_opencode_auth(home: &Path, out: &mut Vec<DiscoveredProviderSource>) {
    for rel in OPENCODE_AUTH_PATHS {
        let Some(text) = read_bounded(home, rel, MAX_FILE_BYTES) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(entries) = value.as_object() else {
            continue;
        };
        for (raw_provider, entry) in entries {
            if out.len() >= MAX_ENTRIES {
                return;
            }
            let provider = sanitize_token(raw_provider);
            if provider.is_empty() {
                continue;
            }
            let fields = entry.as_object();
            let has_value = |name: &str| {
                fields
                    .and_then(|fields| fields.get(name))
                    .and_then(|value| value.as_str())
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(false)
            };
            let entry_type = fields
                .and_then(|fields| fields.get("type"))
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let (usable, reason) = if has_value("key") {
                (true, None)
            } else if entry_type == "oauth" || has_value("access") || has_value("refresh") {
                // An OAuth access token expires and cannot be refreshed through
                // a plain API-key import; the OpenCode card owns that flow.
                (
                    false,
                    Some("OpenCode sign-in found; connect it with the OpenCode card".to_string()),
                )
            } else {
                (
                    false,
                    Some("No saved credential in this OpenCode entry".to_string()),
                )
            };
            out.push(DiscoveredProviderSource {
                id: format!("opencode-auth:{provider}"),
                provider: map_opencode_provider(&provider),
                label: format!("OpenCode · {provider}"),
                source_kind: "opencode_auth".to_string(),
                source_path: display_path(rel),
                usable,
                reason,
            });
        }
    }
}

fn scan_opencode_config(home: &Path, out: &mut Vec<DiscoveredProviderSource>) {
    for rel in OPENCODE_CONFIG_PATHS {
        let Some(text) = read_bounded(home, rel, MAX_FILE_BYTES) else {
            continue;
        };
        // JSONC may carry comments; a strict parse failure still means the file
        // exists, so fall back to one generic detection row.
        let provider_ids = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|value| {
                value
                    .get("provider")
                    .and_then(|providers| providers.as_object())
                    .map(|providers| providers.keys().cloned().collect::<Vec<_>>())
            })
            .filter(|ids| !ids.is_empty())
            .unwrap_or_else(|| vec![String::new()]);
        for raw in provider_ids {
            if out.len() >= MAX_ENTRIES {
                return;
            }
            let provider = sanitize_token(&raw);
            let provider = if provider.is_empty() {
                "opencode".to_string()
            } else {
                provider
            };
            out.push(DiscoveredProviderSource {
                id: format!("opencode-config:{provider}"),
                provider: map_opencode_provider(&provider),
                label: if raw.is_empty() {
                    "OpenCode config".to_string()
                } else {
                    format!("OpenCode config · {provider}")
                },
                source_kind: "opencode_config".to_string(),
                source_path: display_path(rel),
                usable: false,
                reason: Some(format!(
                    "Configured in OpenCode; sign in with the {} card",
                    provider_card(&provider)
                )),
            });
        }
    }
}

fn scan_cli_homes(home: &Path, out: &mut Vec<DiscoveredProviderSource>) {
    for candidate in CLI_HOMES {
        if out.len() >= MAX_ENTRIES {
            return;
        }
        let Some(rel) = candidate.paths.iter().find(|rel| exists_bounded(home, rel)) else {
            continue;
        };
        out.push(DiscoveredProviderSource {
            id: format!("cli-home:{}", candidate.provider),
            provider: candidate.provider.to_string(),
            label: candidate.label.to_string(),
            source_kind: "cli_home".to_string(),
            source_path: display_path(rel),
            usable: false,
            reason: Some(format!(
                "detected - sign in via the {} card",
                candidate.card
            )),
        });
    }
}

fn map_opencode_provider(provider: &str) -> String {
    match provider {
        "google" => "gemini".to_string(),
        "xai" => "grok".to_string(),
        "zai" => "glm".to_string(),
        other => other.to_string(),
    }
}

fn provider_card(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "Claude",
        "openai" => "OpenAI",
        "gemini" | "google" => "Gemini",
        "deepseek" => "DeepSeek",
        "openrouter" => "OpenRouter",
        "grok" | "xai" => "Grok",
        "opencode" => "OpenCode",
        "opencode-go" => "OpenCode Go",
        _ => "provider",
    }
}

/// The whole scan. Pure over `home` and `env`, so tests can point it at a
/// throwaway home without touching the real one.
pub fn discover_existing(
    home: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<DiscoveredProviderSource> {
    let mut entries = Vec::new();
    scan_env(env, &mut entries);
    scan_haru_cli(home, env, &mut entries);
    scan_opencode_auth(home, &mut entries);
    scan_opencode_config(home, &mut entries);
    scan_cli_homes(home, &mut entries);
    entries.truncate(MAX_ENTRIES);

    // One row per id, and an OpenCode auth entry makes its config copy noise.
    let auth_providers: Vec<String> = entries
        .iter()
        .filter(|entry| entry.source_kind == "opencode_auth")
        .map(|entry| entry.provider.clone())
        .collect();
    let mut seen = Vec::new();
    entries.retain(|entry| {
        if entry.source_kind == "opencode_config" && auth_providers.contains(&entry.provider) {
            return false;
        }
        if seen.contains(&entry.id) {
            return false;
        }
        seen.push(entry.id.clone());
        true
    });
    entries
}

// -- explicit import ----------------------------------------------------------

/// The credential one "Use" resolves. It stays inside the backend; callers
/// only ever see [`ProviderImportResult`].
struct ImportPlan {
    provider: String,
    key: String,
    base_url: Option<String>,
    model: Option<String>,
}

fn import_plan(
    home: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    source_id: &str,
) -> Result<ImportPlan, String> {
    if let Some(key_name) = source_id.strip_prefix("env:") {
        let candidate = ENV_CANDIDATES
            .iter()
            .find(|candidate| candidate.key == key_name)
            .ok_or_else(|| "Unknown provider source".to_string())?;
        let key = env(candidate.key)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("{} is no longer set", candidate.key))?;
        let preset = crate::provider_models::preset(candidate.provider);
        return Ok(ImportPlan {
            provider: candidate.provider.to_string(),
            key,
            base_url: preset.as_ref().map(|preset| preset.base_url.clone()),
            model: preset.map(|preset| preset.default_model.to_string()),
        });
    }

    if source_id == "haru-cli" {
        // The raw load error is not forwarded: a TOML parse message can quote
        // the offending line, and that line may hold the API key.
        let config = haru_config::GlobalConfig::load()
            .map_err(|_| "The CLI config could not be read".to_string())?;
        let provider = config.provider.id.trim().to_ascii_lowercase();
        if provider.is_empty() {
            return Err("The CLI config has no provider".to_string());
        }
        let key = config
            .resolved_api_key()
            .ok_or_else(|| "The CLI config has no API key".to_string())?;
        return Ok(ImportPlan {
            provider,
            key,
            base_url: non_empty(config.provider.endpoint),
            model: non_empty(config.provider.model),
        });
    }

    if let Some(wanted) = source_id.strip_prefix("opencode-auth:") {
        let wanted = sanitize_token(wanted);
        for rel in OPENCODE_AUTH_PATHS {
            let Some(text) = read_bounded(home, rel, MAX_FILE_BYTES) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let Some(entries) = value.as_object() else {
                continue;
            };
            for (raw_provider, entry) in entries {
                if sanitize_token(raw_provider) != wanted {
                    continue;
                }
                let key = entry
                    .get("key")
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|key| !key.is_empty())
                    .ok_or_else(|| "This OpenCode entry has no importable API key".to_string())?;
                let provider = map_opencode_provider(&wanted);
                let preset = crate::provider_models::preset(&provider);
                return Ok(ImportPlan {
                    provider,
                    key: key.to_string(),
                    base_url: preset.as_ref().map(|preset| preset.base_url.clone()),
                    model: preset.map(|preset| preset.default_model.to_string()),
                });
            }
        }
        return Err("This OpenCode entry was not found".to_string());
    }

    Err("Unknown provider source".to_string())
}

fn non_empty(value: String) -> Option<String> {
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

// -- Tauri commands -----------------------------------------------------------

/// Report existing provider sources. Read-only and secret-free.
#[tauri::command]
pub async fn provider_discover_existing() -> Result<Vec<DiscoveredProviderSource>, String> {
    let home = haru_config::home_dir();
    tauri::async_runtime::spawn_blocking(move || {
        discover_existing(&home, &|name| std::env::var(name).ok())
    })
    .await
    .map_err(|error| format!("provider discovery join failed: {error}"))
}

/// Import one detected source into the encrypted provider store. The frontend
/// passes only the opaque source id from [`provider_discover_existing`].
#[tauri::command]
pub async fn provider_import_existing(source_id: String) -> Result<ProviderImportResult, String> {
    if source_id.trim().is_empty() || source_id.len() > 200 {
        return Err("Unknown provider source".to_string());
    }
    let home = haru_config::home_dir();
    let plan = tauri::async_runtime::spawn_blocking(move || {
        import_plan(&home, &|name| std::env::var(name).ok(), &source_id)
    })
    .await
    .map_err(|error| format!("provider import join failed: {error}"))??;

    let provider = plan.provider.clone();
    provider_set(plan.provider, Some(plan.key), plan.base_url, plan.model).await?;
    Ok(ProviderImportResult {
        provider: provider.clone(),
        imported: true,
        message: format!("Imported {provider}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_HOME: AtomicU64 = AtomicU64::new(0);

    struct TempHome(PathBuf);

    impl TempHome {
        fn new(tag: &str) -> Self {
            let unique = NEXT_HOME.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "haru-discovery-{tag}-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("create temp home");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write(&self, rel: &str, contents: &str) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
            std::fs::write(path, contents).expect("write fixture");
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn detects_the_haru_cli_provider_without_exposing_its_key() {
        let home = TempHome::new("haru-cli");
        home.write(
            HARU_CLI_CONFIG,
            "[provider]\nid = \"deepseek\"\nmodel = \"deepseek-v4-flash\"\n\
             endpoint = \"https://api.deepseek.com\"\napi_key = \"sk-super-secret\"\n",
        );
        let entries = discover_existing(home.path(), &no_env);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].source_kind, "haru_cli");
        assert_eq!(entries[0].provider, "deepseek");
        assert_eq!(entries[0].source_path, "~/.haru/cli.toml");
        assert!(entries[0].usable);
        let json = serde_json::to_string(&entries).expect("serialize");
        assert!(!json.contains("sk-super-secret"));
    }

    #[test]
    fn cli_provider_key_can_come_from_an_environment_variable() {
        let home = TempHome::new("haru-cli-env");
        home.write(
            HARU_CLI_CONFIG,
            "[provider]\nid = \"openai\"\napi_key_env = \"HARU_TEST_OPENAI_KEY\"\n",
        );
        let env = |name: &str| (name == "HARU_TEST_OPENAI_KEY").then(|| "sk-from-env".to_string());
        let entries = discover_existing(home.path(), &env);
        assert!(entries
            .iter()
            .any(|entry| entry.source_kind == "haru_cli" && entry.usable));
        let json = serde_json::to_string(&entries).expect("serialize");
        assert!(!json.contains("sk-from-env"));
    }

    #[test]
    fn reports_environment_keys_by_presence_only() {
        let home = TempHome::new("env");
        let env = |name: &str| (name == "OPENAI_API_KEY").then(|| "sk-env-secret".to_string());
        let entries = discover_existing(home.path(), &env);
        let openai = entries
            .iter()
            .find(|entry| entry.id == "env:OPENAI_API_KEY")
            .expect("openai env entry");
        assert!(openai.usable);
        assert_eq!(openai.source_path, "$OPENAI_API_KEY");
        let json = serde_json::to_string(&entries).expect("serialize");
        assert!(!json.contains("sk-env-secret"));
    }

    #[test]
    fn one_env_entry_per_provider() {
        let home = TempHome::new("env-dedupe");
        let env = |name: &str| {
            matches!(name, "GEMINI_API_KEY" | "GOOGLE_API_KEY").then(|| "key".to_string())
        };
        let entries = discover_existing(home.path(), &env);
        let gemini: Vec<_> = entries
            .iter()
            .filter(|entry| entry.provider == "gemini")
            .collect();
        assert_eq!(gemini.len(), 1);
    }

    #[test]
    fn reads_opencode_auth_provider_ids_but_never_tokens() {
        let home = TempHome::new("opencode-auth");
        home.write(
            ".local/share/opencode/auth.json",
            r#"{
                "anthropic": { "type": "api", "key": "sk-ant-secret" },
                "openai": { "type": "oauth", "access": "oauth-access", "refresh": "oauth-refresh" }
            }"#,
        );
        let entries = discover_existing(home.path(), &no_env);
        let anthropic = entries
            .iter()
            .find(|entry| entry.provider == "anthropic")
            .expect("anthropic entry");
        assert!(anthropic.usable);
        let openai = entries
            .iter()
            .find(|entry| entry.provider == "openai" && entry.source_kind == "opencode_auth")
            .expect("openai entry");
        assert!(!openai.usable);
        assert!(openai
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("OpenCode card"));

        let json = serde_json::to_string(&entries).expect("serialize");
        for secret in ["sk-ant-secret", "oauth-access", "oauth-refresh"] {
            assert!(!json.contains(secret), "leaked {secret}");
        }
    }

    #[test]
    fn opencode_config_is_detection_only_and_does_not_echo_keys() {
        let home = TempHome::new("opencode-config");
        home.write(
            ".config/opencode/opencode.json",
            r#"{"provider":{"openrouter":{"options":{"apiKey":"sk-or-secret"}}}}"#,
        );
        let entries = discover_existing(home.path(), &no_env);
        let config = entries
            .iter()
            .find(|entry| entry.source_kind == "opencode_config")
            .expect("config entry");
        assert!(!config.usable);
        assert!(config.reason.as_deref().unwrap_or("").contains("sign in"));
        let json = serde_json::to_string(&entries).expect("serialize");
        assert!(!json.contains("sk-or-secret"));
    }

    #[test]
    fn detects_third_party_cli_homes_without_reading_them() {
        let home = TempHome::new("cli-homes");
        std::fs::create_dir_all(home.path().join(".claude")).expect("claude home");
        std::fs::create_dir_all(home.path().join(".codex")).expect("codex home");
        home.write(".claude/credentials.json", r#"{"token":"claude-secret"}"#);
        let entries = discover_existing(home.path(), &no_env);
        let claude = entries
            .iter()
            .find(|entry| entry.provider == "anthropic")
            .expect("claude entry");
        assert!(!claude.usable);
        assert_eq!(claude.source_kind, "cli_home");
        assert_eq!(
            claude.reason.as_deref(),
            Some("detected - sign in via the Claude card")
        );
        assert!(entries.iter().any(|entry| entry.provider == "openai"));
        let json = serde_json::to_string(&entries).expect("serialize");
        assert!(!json.contains("claude-secret"));
    }

    #[test]
    fn tolerates_missing_and_oversized_files() {
        let home = TempHome::new("bounds");
        assert!(discover_existing(home.path(), &no_env).is_empty());
        home.write(
            ".local/share/opencode/auth.json",
            &"x".repeat((MAX_FILE_BYTES + 1) as usize),
        );
        assert!(discover_existing(home.path(), &no_env).is_empty());
    }

    #[test]
    fn ignores_a_path_that_is_not_a_file() {
        let home = TempHome::new("not-a-file");
        std::fs::create_dir_all(home.path().join(".local/share/opencode/auth.json"))
            .expect("directory where a file is expected");
        assert!(discover_existing(home.path(), &no_env).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn ignores_an_unreadable_file() {
        use std::os::unix::fs::PermissionsExt;
        let home = TempHome::new("permission");
        home.write(
            ".local/share/opencode/auth.json",
            r#"{"anthropic":{"type":"api","key":"sk-hidden"}}"#,
        );
        let path = home.path().join(".local/share/opencode/auth.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let entries = discover_existing(home.path(), &no_env);
        assert!(!entries
            .iter()
            .any(|entry| entry.source_kind == "opencode_auth"));
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    #[test]
    fn does_not_follow_a_symlink_out_of_home() {
        let home = TempHome::new("symlink-home");
        let outside = TempHome::new("symlink-outside");
        outside.write(
            "auth.json",
            r#"{"anthropic":{"type":"api","key":"sk-outside"}}"#,
        );
        let link_dir = home.path().join(".local/share/opencode");
        std::fs::create_dir_all(&link_dir).expect("link dir");
        let link = link_dir.join("auth.json");
        let target = outside.path().join("auth.json");
        let created = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&target, &link)
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_file(&target, &link)
            }
            #[cfg(not(any(unix, windows)))]
            {
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "symlink unsupported",
                ))
            }
        };
        if created.is_err() {
            // Windows without Developer Mode cannot create symlinks. The
            // containment check is still exercised by `read_bounded` on the
            // canonicalized path; skip only the fixture.
            return;
        }
        let entries = discover_existing(home.path(), &no_env);
        assert!(!entries
            .iter()
            .any(|entry| entry.source_kind == "opencode_auth"));
        let json = serde_json::to_string(&entries).expect("serialize");
        assert!(!json.contains("sk-outside"));
    }

    #[test]
    fn cli_provider_parser_reads_only_the_provider_table() {
        let table = parse_cli_provider(
            "[defaults]\ndir = \"x\"\n\n[provider]\nid = \"openai\"\n\
             api_key = \"sk-a=b#c\"\nmodel = \"gpt-5\"\napi_key_env = \"\"\n",
        );
        assert_eq!(table.id, "openai");
        assert_eq!(table.model, "gpt-5");
        assert!(table.api_key_present);
        assert!(table.api_key_env.is_empty());
    }

    #[test]
    fn import_plan_resolves_an_env_source_with_catalog_defaults() {
        let home = TempHome::new("import-env");
        let env = |name: &str| (name == "OPENAI_API_KEY").then(|| "sk-import".to_string());
        let plan = import_plan(home.path(), &env, "env:OPENAI_API_KEY").expect("plan");
        assert_eq!(plan.provider, "openai");
        assert_eq!(plan.key, "sk-import");
        assert!(plan.base_url.unwrap_or_default().contains("openai"));
        assert!(plan.model.is_some());
    }

    #[test]
    fn import_plan_rejects_unknown_and_detection_only_sources() {
        let home = TempHome::new("import-unknown");
        assert!(import_plan(home.path(), &no_env, "cli-home:anthropic").is_err());
        assert!(import_plan(home.path(), &no_env, "env:NOT_A_REAL_KEY").is_err());
        assert!(import_plan(home.path(), &no_env, "").is_err());
    }
}
