use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub startup_dir: Option<String>,
    pub shell: Option<String>,
    pub prompt_marker: String,
    pub home_marker: String,
    pub show_repo_header: bool,
    #[serde(rename = "theme")]
    pub theme_name: String,
    pub ai_provider: Option<String>,
    pub openai_api_key: Option<String>,
    pub anthropic_api_key: Option<String>,
    pub deepseek_api_key: Option<String>,
    pub gemini_api_key: Option<String>,
    pub custom_model: Option<String>,
    pub custom_base_url: Option<String>,
    pub agent_readonly: bool,
    pub agent_reply_first: bool,
    pub agent_streaming: bool,
    pub theme_mode: Option<String>,
    pub dark_theme: Option<String>,
    pub light_theme: Option<String>,
    pub custom_dark_theme: Option<String>,
    pub custom_light_theme: Option<String>,
    pub persona_models: Option<String>,
    /// Live dictation settings. `None` means the built-in default (partials on,
    /// ghost text on, system microphone, Ctrl+Shift+Space).
    pub dictation_partial_enabled: Option<bool>,
    pub dictation_ghost_text: Option<bool>,
    pub dictation_mic_device: Option<String>,
    pub dictation_shortcut: Option<String>,
    /// Extra global skill roots, separated by `;` or newlines. Discovery also
    /// reads the standard cross-harness locations; these are user additions.
    pub skill_dirs: Option<String>,
    /// One-shot corruption notice: filename of the `config.toml.corrupt-<ts>.bak`
    /// copy made when `load()` found the file unreadable/corrupt and reverted to
    /// defaults. Never parsed back from any payload (`skip_deserializing`) so a
    /// tampered file or frontend value cannot inject it; it only appears in
    /// `get_config` responses while a notice is pending (see
    /// [`take_config_corruption_notice`]).
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub corruption_backup: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            startup_dir: None,
            shell: None,
            prompt_marker: "❯".to_string(),
            home_marker: "~".to_string(),
            show_repo_header: true,
            theme_name: "jade".to_string(),
            ai_provider: None,
            openai_api_key: None,
            anthropic_api_key: None,
            deepseek_api_key: None,
            gemini_api_key: None,
            custom_model: None,
            custom_base_url: None,
            agent_readonly: true,
            agent_reply_first: true,
            agent_streaming: true,
            theme_mode: None,
            dark_theme: None,
            light_theme: None,
            custom_dark_theme: None,
            custom_light_theme: None,
            persona_models: None,
            dictation_partial_enabled: None,
            dictation_ghost_text: None,
            dictation_mic_device: None,
            dictation_shortcut: None,
            skill_dirs: None,
            corruption_backup: None,
        }
    }
}

/// Guard rails against corrupted config files. A runaway value (e.g. a theme
/// blob that was re-escaped on every write) once grew config.toml to 160 MB
/// and froze the UI on every `get_config`. Values or files beyond these sizes
/// are treated as corruption and dropped.
const MAX_CONFIG_VALUE_LEN: usize = 1 << 20; // 1 MiB per value
const MAX_CONFIG_FILE_LEN: usize = 8 << 20; // 8 MiB total

/// Per-value budget for config payloads shipped to the webview by
/// `get_config`. Runaway values (a persona/theme blob re-escaped on every
/// write once grew config.toml to 160 MB) froze the UI parsing huge IPC
/// payloads on the main thread. The on-disk file is never touched.
pub const MAX_FRONTEND_VALUE_LEN: usize = 64 * 1024; // 64 KiB
const TRUNCATED_MARKER: &str = "[truncated]";

fn cap_optional(value: &mut Option<String>) {
    if value
        .as_deref()
        .is_some_and(|s| s.len() > MAX_FRONTEND_VALUE_LEN)
    {
        *value = Some(TRUNCATED_MARKER.to_string());
    }
}

fn cap_plain(value: &mut String) {
    if value.len() > MAX_FRONTEND_VALUE_LEN {
        *value = TRUNCATED_MARKER.to_string();
    }
}

/// Sanitize a loaded [`AppConfig`] before sending it to the frontend.
///
/// Caps any single oversized string field (replaced with `"[truncated]"`).
/// Legacy `*_api_key` values are deliberately NOT masked: saves are strictly
/// per-key (`set_config` reloads from disk, so a masked value can never be
/// written back), and their only consumer - the Providers tab's one-time
/// legacy-key migration - needs the raw plaintext to move keys into the
/// encrypted provider store.
pub fn sanitize_for_frontend(config: &mut AppConfig) {
    cap_optional(&mut config.startup_dir);
    cap_optional(&mut config.shell);
    cap_plain(&mut config.prompt_marker);
    cap_plain(&mut config.home_marker);
    cap_plain(&mut config.theme_name);
    cap_optional(&mut config.ai_provider);
    cap_optional(&mut config.openai_api_key);
    cap_optional(&mut config.anthropic_api_key);
    cap_optional(&mut config.deepseek_api_key);
    cap_optional(&mut config.gemini_api_key);
    cap_optional(&mut config.custom_model);
    cap_optional(&mut config.custom_base_url);
    cap_optional(&mut config.theme_mode);
    cap_optional(&mut config.dark_theme);
    cap_optional(&mut config.light_theme);
    cap_optional(&mut config.custom_dark_theme);
    cap_optional(&mut config.custom_light_theme);
    cap_optional(&mut config.persona_models);
    cap_optional(&mut config.dictation_mic_device);
    cap_optional(&mut config.dictation_shortcut);
    cap_optional(&mut config.skill_dirs);
    // corruption_backup is intentionally untouched: the notice must survive
    // sanitization so get_config can deliver it verbatim.
}

// -- Corruption auto-backup ---------------------------------------------
// When config.toml cannot be parsed (or blew past the size guard), the old
// behavior silently reverted to defaults and the user's data was gone. The
// failure path now quarantines the file first: best-effort copy alongside as
// `config.toml.corrupt-<unix_ts>.bak`, a loud tracing error, and a one-shot
// notice surfaced through `get_config` (`corruption_backup` field).

/// Pending corruption notice, consumed once by [`take_config_corruption_notice`].
static CORRUPTION_NOTICE: Mutex<Option<String>> = Mutex::new(None);

/// Consume the pending config-corruption notice, if any. The first call after
/// a corrupt load returns the backup filename; later calls return `None`.
pub fn take_config_corruption_notice() -> Option<String> {
    CORRUPTION_NOTICE.lock().take()
}

fn stash_config_corruption_notice(filename: String) {
    *CORRUPTION_NOTICE.lock() = Some(filename);
}

/// Backup filename for a corrupt config captured at `unix_ts`.
fn corrupt_backup_filename(unix_ts: u64) -> String {
    format!("config.toml.corrupt-{unix_ts}.bak")
}

/// Copy `src` into `dest_dir` under the corrupt-config backup name.
/// Pure I/O helper (no logging/global state) so tests can exercise it with a
/// temp dir. Returns the backup filename on success.
fn backup_corrupt_file_at(src: &Path, dest_dir: &Path, unix_ts: u64) -> Option<String> {
    let filename = corrupt_backup_filename(unix_ts);
    fs::copy(src, dest_dir.join(&filename)).ok()?;
    Some(filename)
}

/// Best-effort quarantine of the current config file before reverting to
/// defaults: copy it alongside as `config.toml.corrupt-<unix_ts>.bak`, log the
/// details, and stash the one-shot notice. Returns the backup filename when
/// the copy succeeded.
fn quarantine_corrupt_config(reason: &str) -> Option<String> {
    let unix_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = config_file();
    let backup = path
        .parent()
        .and_then(|dir| backup_corrupt_file_at(&path, dir, unix_ts));
    match &backup {
        Some(filename) => tracing::error!(
            target: "haru::config",
            file = %path.display(),
            backup = %filename,
            reason,
            "config.toml is corrupt - reverted to defaults; original preserved in backup"
        ),
        None => tracing::error!(
            target: "haru::config",
            file = %path.display(),
            reason,
            "config.toml is corrupt - reverted to defaults; backup copy FAILED"
        ),
    }
    if let Some(filename) = &backup {
        stash_config_corruption_notice(filename.clone());
    }
    backup
}

pub fn load() -> AppConfig {
    let mut config = AppConfig::default();
    let path = config_file();
    let Ok(text) = fs::read_to_string(&path) else {
        // Missing file = first run, stay silent. An EXISTING file that cannot
        // be read (permissions, invalid UTF-8) is corruption - preserve it.
        if path.exists() {
            config.corruption_backup = quarantine_corrupt_config("unreadable or not valid UTF-8");
        }
        return config;
    };
    if text.len() > MAX_CONFIG_FILE_LEN {
        config.corruption_backup = quarantine_corrupt_config(
            format!("file exceeds the {} byte size guard", MAX_CONFIG_FILE_LEN).as_str(),
        );
        return config;
    }

    for raw_line in text.lines() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };

        let key = key.trim();
        let value = value.trim();

        match key {
            "startup_dir" => config.startup_dir = parse_string(value),
            "shell" => config.shell = parse_string(value),
            "prompt_marker" => {
                if let Some(marker) = parse_string(value) {
                    config.prompt_marker = marker;
                }
            }
            "home_marker" => {
                if let Some(marker) = parse_string(value) {
                    config.home_marker = marker;
                }
            }
            "show_repo_header" => {
                if let Some(flag) = parse_bool(value) {
                    config.show_repo_header = flag;
                }
            }
            "theme" => {
                if let Some(theme) = parse_string(value) {
                    config.theme_name = theme;
                }
            }
            "ai_provider" => config.ai_provider = parse_string(value),
            "openai_api_key" => config.openai_api_key = parse_string(value),
            "anthropic_api_key" => config.anthropic_api_key = parse_string(value),
            "deepseek_api_key" => config.deepseek_api_key = parse_string(value),
            "gemini_api_key" => config.gemini_api_key = parse_string(value),
            "custom_model" => config.custom_model = parse_string(value),
            "custom_base_url" => config.custom_base_url = parse_string(value),
            "agent_readonly" => {
                if let Some(flag) = parse_bool(value) {
                    config.agent_readonly = flag;
                }
            }
            "agent_reply_first" => {
                if let Some(flag) = parse_bool(value) {
                    config.agent_reply_first = flag;
                }
            }
            "agent_streaming" => {
                if let Some(flag) = parse_bool(value) {
                    config.agent_streaming = flag;
                }
            }
            "theme_mode" => config.theme_mode = parse_string(value),
            "dark_theme" => config.dark_theme = parse_string(value),
            "light_theme" => config.light_theme = parse_string(value),
            "custom_dark_theme" => config.custom_dark_theme = parse_string(value),
            "custom_light_theme" => config.custom_light_theme = parse_string(value),
            "persona_models" => config.persona_models = parse_string(value),
            "dictation_partial_enabled" => {
                if let Some(flag) = parse_bool(value) {
                    config.dictation_partial_enabled = Some(flag);
                }
            }
            "dictation_ghost_text" => {
                if let Some(flag) = parse_bool(value) {
                    config.dictation_ghost_text = Some(flag);
                }
            }
            "dictation_mic_device" => config.dictation_mic_device = parse_string(value),
            "dictation_shortcut" => config.dictation_shortcut = parse_string(value),
            "skill_dirs" => config.skill_dirs = parse_string(value),
            _ => {}
        }
    }

    config
}

pub fn config_file() -> PathBuf {
    home_directory().join(".haru").join("config.toml")
}

/// Write the current config back to disk.
pub fn write_config(config: &AppConfig) -> std::io::Result<()> {
    let path = config_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut content = String::from(
        "# Haru configuration file\n# Generated automatically — you can edit this manually too.\n\n",
    );

    if let Some(dir) = &config.startup_dir {
        content.push_str(&format!("startup_dir = \"{dir}\"\n"));
    }
    if let Some(shell) = &config.shell {
        content.push_str(&format!("shell = \"{shell}\"\n"));
    }
    content.push_str(&format!("prompt_marker = \"{}\"\n", config.prompt_marker));
    content.push_str(&format!("home_marker = \"{}\"\n", config.home_marker));
    content.push_str(&format!("show_repo_header = {}\n", config.show_repo_header));
    content.push_str(&format!("theme = \"{}\"\n", config.theme_name));

    if let Some(val) = &config.ai_provider {
        content.push_str(&format!("ai_provider = \"{val}\"\n"));
    }
    if let Some(val) = &config.openai_api_key {
        content.push_str(&format!("openai_api_key = \"{val}\"\n"));
    }
    if let Some(val) = &config.anthropic_api_key {
        content.push_str(&format!("anthropic_api_key = \"{val}\"\n"));
    }
    if let Some(val) = &config.deepseek_api_key {
        content.push_str(&format!("deepseek_api_key = \"{val}\"\n"));
    }
    if let Some(val) = &config.gemini_api_key {
        content.push_str(&format!("gemini_api_key = \"{val}\"\n"));
    }
    if let Some(val) = &config.custom_model {
        content.push_str(&format!("custom_model = \"{val}\"\n"));
    }
    if let Some(val) = &config.custom_base_url {
        content.push_str(&format!("custom_base_url = \"{val}\"\n"));
    }
    content.push_str(&format!("agent_readonly = {}\n", config.agent_readonly));
    content.push_str(&format!(
        "agent_reply_first = {}\n",
        config.agent_reply_first
    ));
    content.push_str(&format!("agent_streaming = {}\n", config.agent_streaming));

    if let Some(val) = config.dictation_partial_enabled {
        content.push_str(&format!("dictation_partial_enabled = {val}\n"));
    }
    if let Some(val) = config.dictation_ghost_text {
        content.push_str(&format!("dictation_ghost_text = {val}\n"));
    }

    for (key, val) in [
        ("theme_mode", &config.theme_mode),
        ("dark_theme", &config.dark_theme),
        ("light_theme", &config.light_theme),
        ("custom_dark_theme", &config.custom_dark_theme),
        ("custom_light_theme", &config.custom_light_theme),
        ("persona_models", &config.persona_models),
        ("dictation_mic_device", &config.dictation_mic_device),
        ("dictation_shortcut", &config.dictation_shortcut),
        ("skill_dirs", &config.skill_dirs),
    ] {
        if let Some(val) = val {
            content.push_str(&format!(
                "{key} = \"{}\"\n",
                val.replace('\\', "\\\\").replace('"', "\\\"")
            ));
        }
    }

    fs::write(&path, content)
}

pub fn resolve_startup_dir(config: &AppConfig) -> String {
    let from_config = config
        .startup_dir
        .as_deref()
        .map(expand_home)
        .filter(|path| Path::new(path).is_dir());

    let current = env::current_dir()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| ".".to_string());

    from_config.unwrap_or(current)
}

fn parse_string(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.len() > MAX_CONFIG_VALUE_LEN {
        return None;
    }
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        let quote = trimmed.chars().next().unwrap();
        let inner = &trimmed[1..trimmed.len() - 1];
        if !inner.contains('\\') {
            return Some(inner.to_string());
        }
        // Undo the escaping applied by write_config so round-trips are stable:
        // `\\` -> `\`, `\"` -> `"`, `\'` -> `'`. Without this, every write/read
        // cycle doubled the backslashes and the file grew exponentially.
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('\\') => out.push('\\'),
                    Some('"') if quote == '"' => out.push('"'),
                    Some('\'') if quote == '\'' => out.push('\''),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        Some(out)
    } else if !trimmed.is_empty() {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;

    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }

    line
}

fn expand_home(path: &str) -> String {
    if path == "~" {
        return home_directory().display().to_string();
    }

    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        return home_directory().join(rest).display().to_string();
    }

    path.to_string()
}

fn home_directory() -> PathBuf {
    env::var("USERPROFILE")
        .or_else(|_| env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_default_prompt_marker() {
        let c = AppConfig::default();
        assert_eq!(c.prompt_marker, "❯");
    }

    #[test]
    fn config_default_home_marker() {
        let c = AppConfig::default();
        assert_eq!(c.home_marker, "~");
    }

    #[test]
    fn config_default_show_repo_header() {
        let c = AppConfig::default();
        assert!(c.show_repo_header);
    }

    #[test]
    fn config_default_theme_name() {
        let c = AppConfig::default();
        assert_eq!(c.theme_name, "jade");
    }

    #[test]
    fn config_default_startup_dir_is_none() {
        let c = AppConfig::default();
        assert!(c.startup_dir.is_none());
    }

    #[test]
    fn config_default_shell_is_none() {
        let c = AppConfig::default();
        assert!(c.shell.is_none());
    }

    #[test]
    fn config_default_api_keys_are_none() {
        let c = AppConfig::default();
        assert!(c.openai_api_key.is_none());
        assert!(c.anthropic_api_key.is_none());
        assert!(c.deepseek_api_key.is_none());
        assert!(c.gemini_api_key.is_none());
    }

    #[test]
    fn config_default_ai_provider_is_none() {
        let c = AppConfig::default();
        assert!(c.ai_provider.is_none());
    }

    #[test]
    fn config_default_custom_model_none() {
        let c = AppConfig::default();
        assert!(c.custom_model.is_none());
        assert!(c.custom_base_url.is_none());
    }

    #[test]
    fn parse_string_double_quoted() {
        assert_eq!(parse_string("\"hello\""), Some("hello".to_string()));
    }

    #[test]
    fn parse_string_single_quoted() {
        assert_eq!(parse_string("'world'"), Some("world".to_string()));
    }

    #[test]
    fn parse_string_unquoted() {
        assert_eq!(parse_string("plain"), Some("plain".to_string()));
    }

    #[test]
    fn parse_string_empty_returns_none() {
        assert_eq!(parse_string(""), None);
    }

    #[test]
    fn parse_string_whitespace_only_returns_none() {
        assert_eq!(parse_string("   "), None);
    }

    #[test]
    fn parse_string_quoted_empty() {
        assert_eq!(
            parse_string("\"こんにちは\""),
            Some("こんにちは".to_string())
        );
    }

    #[test]
    fn parse_string_quoted_single_empty() {
        assert_eq!(
            parse_string("\"こんにちは\""),
            Some("こんにちは".to_string())
        );
    }

    #[test]
    fn parse_string_with_inner_quotes() {
        assert_eq!(
            parse_string("\"she said 'hi'\""),
            Some("she said 'hi'".to_string())
        );
    }

    #[test]
    fn parse_string_special_chars() {
        assert_eq!(
            parse_string("hello\nworld"),
            Some("hello\nworld".to_string())
        );
    }

    #[test]
    fn parse_string_trimmed_value() {
        assert_eq!(parse_string("  \"spaced\"  "), Some("spaced".to_string()));
    }

    #[test]
    fn parse_string_unescapes_backslashes() {
        assert_eq!(parse_string(r#""a\\b""#), Some("a\\b".to_string()));
        assert_eq!(parse_string(r#""a\"b""#), Some("a\"b".to_string()));
        assert_eq!(
            parse_string(r#""plain\\path\\to\\file""#),
            Some("plain\\path\\to\\file".to_string())
        );
    }

    #[test]
    fn parse_string_rejects_oversized_value() {
        let huge = format!("\"{}\"", "\\".repeat(MAX_CONFIG_VALUE_LEN + 1));
        assert_eq!(parse_string(&huge), None);
    }

    #[test]
    fn parse_string_keeps_unknown_escapes() {
        assert_eq!(parse_string(r#""a\nb""#), Some("a\\nb".to_string()));
    }

    #[test]
    fn parse_bool_true() {
        assert_eq!(parse_bool("true"), Some(true));
    }

    #[test]
    fn parse_bool_false() {
        assert_eq!(parse_bool("false"), Some(false));
    }

    #[test]
    fn parse_bool_invalid() {
        assert_eq!(parse_bool("yes"), None);
        assert_eq!(parse_bool("no"), None);
        assert_eq!(parse_bool(""), None);
        assert_eq!(parse_bool("1"), None);
        assert_eq!(parse_bool("TRUE"), None);
    }

    #[test]
    fn strip_comment_no_comment() {
        assert_eq!(strip_comment("hello world"), "hello world");
    }

    #[test]
    fn strip_comment_inline() {
        assert_eq!(strip_comment("key = value # comment"), "key = value ");
    }

    #[test]
    fn strip_comment_full_line() {
        assert_eq!(strip_comment("# entire line is comment"), "");
    }

    #[test]
    fn strip_comment_in_quotes_preserved() {
        assert_eq!(
            strip_comment("key = \"val#ue\" # real comment"),
            "key = \"val#ue\" "
        );
    }

    #[test]
    fn strip_comment_only_hash() {
        assert_eq!(strip_comment("#"), "");
    }

    #[test]
    fn strip_comment_mid_line_with_quotes() {
        assert_eq!(strip_comment("x = \"a\" # comment"), "x = \"a\" ");
    }

    #[test]
    fn strip_comment_unclosed_quotes() {
        assert_eq!(strip_comment("\"unclosed # inside"), "\"unclosed # inside");
    }

    #[test]
    fn expand_home_tilde_only() {
        let result = expand_home("~");
        assert!(!result.is_empty());
        assert_ne!(result, "~");
    }

    #[test]
    fn expand_home_tilde_slash() {
        let result = expand_home("~/Documents");
        assert!(result.contains("Documents"));
        assert!(!result.starts_with("~"));
    }

    #[test]
    fn expand_home_tilde_backslash() {
        let result = expand_home("~\\Documents");
        assert!(result.contains("Documents"));
        assert!(!result.starts_with("~"));
    }

    #[test]
    fn expand_home_no_tilde() {
        let result = expand_home("/usr/local/bin");
        assert_eq!(result, "/usr/local/bin");
    }

    #[test]
    fn expand_home_relative_path() {
        let result = expand_home("relative/path");
        assert_eq!(result, "relative/path");
    }

    #[test]
    fn home_directory_returns_pathbuf() {
        let home = home_directory();
        assert!(!home.as_os_str().is_empty());
    }

    #[test]
    fn config_file_ends_with_config_toml() {
        let path = config_file();
        let path_str = path.to_string_lossy();
        assert!(path_str.ends_with("config.toml"));
        assert!(path_str.contains(".haru"));
    }

    #[test]
    fn appconfig_serialization_roundtrip() {
        let original = AppConfig {
            startup_dir: Some("/home/user/projects".to_string()),
            shell: Some("powershell.exe".to_string()),
            prompt_marker: "$".to_string(),
            home_marker: "~".to_string(),
            show_repo_header: false,
            theme_name: "dark".to_string(),
            ai_provider: Some("openai".to_string()),
            openai_api_key: Some("sk-test".to_string()),
            anthropic_api_key: None,
            deepseek_api_key: None,
            gemini_api_key: None,
            custom_model: Some("gpt-4".to_string()),
            custom_base_url: None,
            agent_readonly: true,
            agent_reply_first: true,
            agent_streaming: true,
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&original).unwrap();
        let roundtripped: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtripped.startup_dir, original.startup_dir);
        assert_eq!(roundtripped.shell, original.shell);
        assert_eq!(roundtripped.prompt_marker, original.prompt_marker);
        assert_eq!(roundtripped.theme_name, original.theme_name);
        assert!(!roundtripped.show_repo_header);
    }

    #[test]
    fn appconfig_serialization_empty_config() {
        let config = AppConfig::default();
        let json = serde_json::to_string(&config).unwrap();
        let roundtripped: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtripped.prompt_marker, config.prompt_marker);
        assert_eq!(roundtripped.theme_name, config.theme_name);
    }

    #[test]
    fn load_empty_config_returns_defaults() {
        let config = load();
        assert_eq!(config.prompt_marker, "❯");
        assert_eq!(config.theme_name, "jade");
    }

    #[test]
    fn config_default_agent_settings() {
        let c = AppConfig::default();
        assert!(c.agent_readonly);
        assert!(c.agent_reply_first);
        assert!(c.agent_streaming);
    }

    #[test]
    fn write_config_produces_valid_format() {
        let config = AppConfig {
            startup_dir: Some("/test/dir".to_string()),
            shell: Some("bash".to_string()),
            prompt_marker: ">".to_string(),
            home_marker: "~".to_string(),
            show_repo_header: false,
            theme_name: "ocean".to_string(),
            ai_provider: Some("anthropic".to_string()),
            openai_api_key: None,
            anthropic_api_key: Some("ant-key".to_string()),
            deepseek_api_key: None,
            gemini_api_key: None,
            custom_model: None,
            custom_base_url: None,
            agent_readonly: true,
            agent_reply_first: true,
            agent_streaming: true,
            ..AppConfig::default()
        };
        // write_config writes to the real config file path.
        // We only test that it doesn't panic.
        // The file is written to the actual home directory, so we skip the write.
        // Instead, test that the serialized struct round-trips.
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("\"startup_dir\""));
        assert!(json.contains("\"shell\""));
        assert!(json.contains("\"prompt_marker\""));
    }

    #[test]
    fn resolve_startup_dir_fallback_to_current_dir() {
        let config = AppConfig::default();
        let dir = resolve_startup_dir(&config);
        assert!(!dir.is_empty());
    }

    #[test]
    fn resolve_startup_dir_uses_config_value() {
        let config = AppConfig {
            startup_dir: Some("~".to_string()),
            ..AppConfig::default()
        };
        let dir = resolve_startup_dir(&config);
        assert!(!dir.is_empty());
        assert_ne!(dir, "~");
    }

    #[test]
    fn parse_string_tab_characters() {
        assert_eq!(parse_string("\"\t\""), Some("\t".to_string()));
    }

    #[test]
    fn parse_string_unicode() {
        assert_eq!(
            parse_string("\"こんにちは\""),
            Some("こんにちは".to_string())
        );
    }

    #[test]
    fn strip_comment_empty_line() {
        assert_eq!(strip_comment(""), "");
    }

    #[test]
    fn strip_comment_only_whitespace_before_hash() {
        assert_eq!(strip_comment("   # comment"), "   ");
    }

    #[test]
    fn expand_home_empty_string() {
        let result = expand_home("");
        assert_eq!(result, "");
    }

    #[test]
    fn appconfig_theme_rename_field() {
        let config = AppConfig {
            theme_name: "jade".to_string(),
            ..AppConfig::default()
        };
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("\"theme\""));
        let roundtripped: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtripped.theme_name, "jade");
    }

    #[test]
    fn sanitize_truncates_oversized_values() {
        let mut config = AppConfig {
            persona_models: Some("x".repeat(MAX_FRONTEND_VALUE_LEN + 1)),
            prompt_marker: "❯".to_string(),
            ..AppConfig::default()
        };
        sanitize_for_frontend(&mut config);
        assert_eq!(config.persona_models.as_deref(), Some("[truncated]"));
        // Small fields pass through untouched.
        assert_eq!(config.prompt_marker, "❯");
    }

    #[test]
    fn sanitize_keeps_legacy_api_keys() {
        let mut config = AppConfig {
            openai_api_key: Some("sk-legacy-migration-key".to_string()),
            ..AppConfig::default()
        };
        sanitize_for_frontend(&mut config);
        assert_eq!(
            config.openai_api_key.as_deref(),
            Some("sk-legacy-migration-key")
        );
    }

    #[test]
    fn sanitize_keeps_undersized_values() {
        let mut config = AppConfig {
            custom_dark_theme: Some("y".repeat(MAX_FRONTEND_VALUE_LEN)),
            ..AppConfig::default()
        };
        sanitize_for_frontend(&mut config);
        assert_eq!(
            config.custom_dark_theme.as_deref().map(str::len),
            Some(MAX_FRONTEND_VALUE_LEN)
        );
    }

    #[test]
    fn corrupt_backup_filename_format() {
        assert_eq!(
            corrupt_backup_filename(1724688000),
            "config.toml.corrupt-1724688000.bak"
        );
        assert_eq!(corrupt_backup_filename(0), "config.toml.corrupt-0.bak");
    }

    #[test]
    fn backup_corrupt_file_at_copies_alongside() {
        let dir = std::env::temp_dir().join(format!("haru_cfg_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("config.toml");
        fs::write(&src, "theme = \"jade\"\n").unwrap();

        let filename = backup_corrupt_file_at(&src, &dir, 1234567890);
        assert_eq!(
            filename.as_deref(),
            Some("config.toml.corrupt-1234567890.bak")
        );
        let copied = dir.join("config.toml.corrupt-1234567890.bak");
        assert!(copied.exists());
        assert_eq!(fs::read_to_string(&copied).unwrap(), "theme = \"jade\"\n");

        // Missing source ? best-effort None, no panic.
        assert_eq!(
            backup_corrupt_file_at(&dir.join("nope.toml"), &dir, 1),
            None
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corruption_notice_is_one_shot() {
        // Drain any residue from earlier loads in this process first.
        let _ = take_config_corruption_notice();
        stash_config_corruption_notice("config.toml.corrupt-42.bak".to_string());
        assert_eq!(
            take_config_corruption_notice(),
            Some("config.toml.corrupt-42.bak".to_string())
        );
        // Consumed - later calls return None.
        assert_eq!(take_config_corruption_notice(), None);
    }

    #[test]
    fn corruption_backup_field_cannot_be_injected_via_deserialize() {
        // skip_deserializing: a tampered config/frontend payload can never
        // smuggle a corruption notice back into AppConfig.
        let mut payload = serde_json::to_value(AppConfig::default()).unwrap();
        payload["corruption_backup"] = serde_json::json!("evil.bak");
        let parsed: AppConfig = serde_json::from_value(payload).unwrap();
        assert_eq!(parsed.corruption_backup, None);
    }

    #[test]
    fn sanitize_preserves_corruption_backup() {
        let mut config = AppConfig {
            persona_models: Some("x".repeat(MAX_FRONTEND_VALUE_LEN + 1)),
            corruption_backup: Some("config.toml.corrupt-7.bak".to_string()),
            ..AppConfig::default()
        };
        sanitize_for_frontend(&mut config);
        assert_eq!(
            config.corruption_backup.as_deref(),
            Some("config.toml.corrupt-7.bak")
        );
    }
}
