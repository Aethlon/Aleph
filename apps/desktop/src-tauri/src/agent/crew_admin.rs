//! Crew administration: sanitized profile export/import, backups and
//! per-crew diagnostics.
//!
//! Profiles live in the global `haru_bots` table. Export and backup documents
//! are intentionally allow-listed: only profile configuration fields are
//! written, never credentials, provider keys, thread/session ids or run
//! history. Free-text fields and memory values pass through the Crew memory
//! secret redactor before leaving the process.
//!
//! Imports are created disabled. A conflicting name is resolved with an
//! ` (imported)` / ` (imported N)` suffix, and imported memory facts are stored
//! as untrusted (`source = "import"`) through the Crew memory API when memory
//! is enabled on the imported profile.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;

use crate::agent::bots::{self, BotCreateInput, BotPatch, BotProfile, CREW_PERMISSION_LEVELS};

pub const CREW_PROFILE_EXPORT_VERSION: u32 = 1;
pub const CREW_BACKUP_EXPORT_VERSION: u32 = 1;
const MAX_PROFILE_IMPORT_BYTES: usize = 1024 * 1024;
const MAX_BACKUP_IMPORT_BYTES: usize = 4 * 1024 * 1024;
const MAX_BACKUP_PROFILES: usize = 100;
const MAX_IMPORTED_FACTS: usize = 200;
const MAX_NAME_CHARS: usize = 200;
const MAX_PERSONA_CHARS: usize = 32_000;
const MAX_NOTES_CHARS: usize = 32_000;
const MAX_DIR_CHARS: usize = 4096;
const MAX_OPTIONAL_CHARS: usize = 256;
const MAX_FACT_VALUE_CHARS: usize = 4000;
const MAX_DIAGNOSTIC_TEXT_CHARS: usize = 500;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn redact_text(input: &str) -> String {
    crate::agent::crew_memory::redact_crew_memory_secrets(input)
}

fn truncate_chars(input: &str, max: usize) -> String {
    if input.chars().count() <= max {
        input.to_string()
    } else {
        input.chars().take(max).collect()
    }
}

fn default_avatar() -> String {
    "nova-idle".to_string()
}

fn default_permission_level() -> String {
    "edits".to_string()
}

fn default_kind() -> String {
    "general".to_string()
}

fn default_memory_enabled() -> bool {
    true
}

/// One sanitized profile field set, shared by profile export, backup export
/// and backup/profile import.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SanitizedCrewProfile {
    pub name: String,
    #[serde(default)]
    pub persona: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default = "default_avatar")]
    pub avatar: String,
    #[serde(default = "default_memory_enabled")]
    pub memory_enabled: bool,
    #[serde(default)]
    pub memory_notes: String,
    #[serde(default = "default_permission_level")]
    pub permission_level: String,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_facts: Vec<SanitizedCrewMemoryFact>,
}

/// One sanitized memory fact. `bot_id` and internal ids are never exported.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SanitizedCrewMemoryFact {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub provenance: String,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CrewProfileExportDocument {
    version: u32,
    exported_at_ms: i64,
    #[serde(flatten)]
    profile: SanitizedCrewProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CrewBackupDocument {
    version: u32,
    exported_at_ms: i64,
    profiles: Vec<SanitizedCrewProfile>,
}

/// Policy and health summary for one Crew member.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrewDiagnostics {
    pub bot_id: String,
    pub name: String,
    pub enabled: bool,
    pub dir: String,
    pub dir_exists: bool,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub provider_available: Option<bool>,
    pub provider_status: String,
    pub tasks_total: u64,
    pub tasks_running: u64,
    pub tasks_failed: u64,
    pub task_failure_rate: f64,
    pub last_task_error: Option<String>,
    pub last_run_at_ms: Option<i64>,
    pub memory_enabled: bool,
    pub memory_count: u64,
    pub audit_count: u64,
    pub audit_last_blocked_at_ms: Option<i64>,
    pub audit_last_blocked_reason: Option<String>,
    pub permission_level: String,
    pub allowed_tools_count: usize,
    pub denied_tools_count: usize,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProviderProbeResult {
    available: Option<bool>,
    status: String,
}

// -- sanitization / export ---------------------------------------------------

fn clean_export_optional(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(redact_text)
}

fn clean_export_tools(tools: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for tool in tools {
        let tool = tool.trim().to_ascii_lowercase();
        if tool.is_empty() || out.contains(&tool) {
            continue;
        }
        out.push(tool);
    }
    out
}

fn sanitize_memory_fact(fact: SanitizedCrewMemoryFact) -> SanitizedCrewMemoryFact {
    SanitizedCrewMemoryFact {
        key: crate::agent::crew_memory::normalize_crew_memory_key(&fact.key),
        value: truncate_chars(&redact_text(fact.value.trim()), MAX_FACT_VALUE_CHARS),
        source: truncate_chars(fact.source.trim(), 64),
        provenance: truncate_chars(fact.provenance.trim(), 128),
        confidence: if fact.confidence.is_finite() {
            fact.confidence.clamp(0.0, 1.0)
        } else {
            0.0
        },
        scope: truncate_chars(fact.scope.trim(), 64),
        verified: fact.verified,
        updated_at_ms: fact.updated_at_ms,
    }
}

fn sanitize_bot_profile(
    bot: &BotProfile,
    memory_facts: Vec<SanitizedCrewMemoryFact>,
) -> SanitizedCrewProfile {
    let kind = bot.kind.trim().to_ascii_lowercase();
    let avatar = bot.avatar.trim();
    let permission = bot.permission_level.trim().to_ascii_lowercase();
    let memory_facts: Vec<SanitizedCrewMemoryFact> = memory_facts
        .into_iter()
        .map(sanitize_memory_fact)
        .filter(|fact| !fact.key.is_empty() && !fact.value.trim().is_empty())
        .collect();
    SanitizedCrewProfile {
        name: redact_text(bot.name.trim()),
        persona: redact_text(bot.persona.trim()),
        kind: if kind.is_empty() {
            default_kind()
        } else {
            kind
        },
        provider: clean_export_optional(bot.provider.as_deref()),
        model: clean_export_optional(bot.model.as_deref()),
        dir: bot.dir.trim().to_string(),
        max_turns: bot.max_turns,
        avatar: if avatar.is_empty() {
            default_avatar()
        } else {
            avatar.to_string()
        },
        memory_enabled: bot.memory_enabled,
        memory_notes: redact_text(bot.memory_notes.trim()),
        permission_level: if permission.is_empty() {
            default_permission_level()
        } else {
            permission
        },
        allowed_tools: clean_export_tools(&bot.allowed_tools),
        denied_tools: clean_export_tools(&bot.denied_tools),
        memory_facts,
    }
}

fn profile_export_json(
    bot: &BotProfile,
    memory_facts: Vec<SanitizedCrewMemoryFact>,
    exported_at_ms: i64,
) -> Result<String, String> {
    let document = CrewProfileExportDocument {
        version: CREW_PROFILE_EXPORT_VERSION,
        exported_at_ms,
        profile: sanitize_bot_profile(bot, memory_facts),
    };
    serde_json::to_string_pretty(&document).map_err(|error| error.to_string())
}

fn backup_export_json(
    profiles: Vec<SanitizedCrewProfile>,
    exported_at_ms: i64,
) -> Result<String, String> {
    let document = CrewBackupDocument {
        version: CREW_BACKUP_EXPORT_VERSION,
        exported_at_ms,
        profiles,
    };
    serde_json::to_string_pretty(&document).map_err(|error| error.to_string())
}

// -- import parsing / validation --------------------------------------------

fn opt_string_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("Field '{key}' must be a string.")),
    }
}

fn opt_bool_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("Field '{key}' must be a boolean.")),
    }
}

fn opt_u32_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<u32>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let value = number
                .as_u64()
                .ok_or_else(|| format!("Field '{key}' must be a non-negative integer."))?;
            if value > u32::MAX as u64 {
                return Err(format!("Field '{key}' is too large."));
            }
            Ok(Some(value as u32))
        }
        Some(_) => Err(format!("Field '{key}' must be a non-negative integer.")),
    }
}

fn string_list_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(value) => out.push(value.clone()),
                    _ => return Err(format!("Field '{key}' must be a list of strings.")),
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!("Field '{key}' must be a list of strings.")),
    }
}

fn clean_import_tool_list(raw: Vec<String>, label: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for item in raw {
        let tool = item.trim().to_ascii_lowercase();
        if tool.is_empty() {
            continue;
        }
        if tool.chars().count() > 128 {
            return Err(format!(
                "A tool name in {label} can be at most 128 characters."
            ));
        }
        if !out.contains(&tool) {
            out.push(tool);
        }
        if out.len() > 256 {
            return Err(format!("{label} can list at most 256 tools."));
        }
    }
    Ok(out)
}

fn parse_memory_facts(
    object: &serde_json::Map<String, Value>,
) -> Result<Vec<SanitizedCrewMemoryFact>, String> {
    let Some(value) = object.get("memory_facts") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value
        .as_array()
        .ok_or_else(|| "Field 'memory_facts' must be a list.".to_string())?;
    let mut facts = Vec::new();
    for item in items.iter().take(MAX_IMPORTED_FACTS) {
        let Some(map) = item.as_object() else {
            return Err("Each memory fact must be an object.".to_string());
        };
        let raw_key = map
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| "Each memory fact needs a string 'key'.".to_string())?;
        let key = crate::agent::crew_memory::normalize_crew_memory_key(raw_key);
        if key.is_empty() {
            continue;
        }
        let raw_value = map
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| "Each memory fact needs a string 'value'.".to_string())?;
        let value = truncate_chars(&redact_text(raw_value.trim()), MAX_FACT_VALUE_CHARS);
        if value.trim().is_empty() {
            continue;
        }
        let confidence = map
            .get("confidence")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .unwrap_or(0.4)
            .clamp(0.0, 1.0);
        let scope = map
            .get("scope")
            .and_then(Value::as_str)
            .map(|value| truncate_chars(value.trim(), 64))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "crew".to_string());
        facts.push(SanitizedCrewMemoryFact {
            key,
            value,
            source: "import".to_string(),
            provenance: "import:untrusted".to_string(),
            confidence,
            scope,
            verified: false,
            updated_at_ms: 0,
        });
    }
    Ok(facts)
}

fn parse_profile_fields(
    object: &serde_json::Map<String, Value>,
    dir_override: Option<&str>,
) -> Result<SanitizedCrewProfile, String> {
    let raw_name = match object.get("name") {
        Some(Value::String(value)) => value.trim().to_string(),
        Some(_) => return Err("Field 'name' must be a string.".to_string()),
        None => return Err("Profile import needs a 'name'.".to_string()),
    };
    if raw_name.is_empty() {
        return Err("Profile import needs a non-empty 'name'.".to_string());
    }
    if raw_name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "Profile name can be at most {MAX_NAME_CHARS} characters."
        ));
    }
    let name = redact_text(&raw_name);

    let raw_persona = opt_string_field(object, "persona")?.unwrap_or_default();
    if raw_persona.chars().count() > MAX_PERSONA_CHARS {
        return Err(format!(
            "Profile persona can be at most {MAX_PERSONA_CHARS} characters."
        ));
    }
    let persona = redact_text(raw_persona.trim());

    let raw_kind = opt_string_field(object, "kind")?.unwrap_or_default();
    let kind = raw_kind.trim().to_ascii_lowercase();
    let kind = if kind.is_empty() {
        default_kind()
    } else {
        kind
    };
    if kind.chars().count() > 32 {
        return Err("A bot kind can be at most 32 characters.".to_string());
    }

    let clean_optional = |key: &str| -> Result<Option<String>, String> {
        let raw = opt_string_field(object, key)?.unwrap_or_default();
        let trimmed = raw.trim();
        if trimmed.chars().count() > MAX_OPTIONAL_CHARS {
            return Err(format!(
                "Field '{key}' can be at most {MAX_OPTIONAL_CHARS} characters."
            ));
        }
        Ok((!trimmed.is_empty()).then(|| redact_text(trimmed)))
    };
    let provider = clean_optional("provider")?;
    let model = clean_optional("model")?;

    let raw_dir = opt_string_field(object, "dir")?.unwrap_or_default();
    let dir = match dir_override {
        Some(override_dir) => {
            let trimmed = override_dir.trim();
            if trimmed.is_empty() {
                return Err("Working directory override must not be empty.".to_string());
            }
            if trimmed.chars().count() > MAX_DIR_CHARS {
                return Err(format!(
                    "Working directory can be at most {MAX_DIR_CHARS} characters."
                ));
            }
            trimmed.to_string()
        }
        None => {
            let trimmed = raw_dir.trim();
            if trimmed.is_empty() {
                return Err(
                    "Profile import needs a non-empty 'dir' (or provide a directory override)."
                        .to_string(),
                );
            }
            if trimmed.chars().count() > MAX_DIR_CHARS {
                return Err(format!(
                    "Working directory can be at most {MAX_DIR_CHARS} characters."
                ));
            }
            trimmed.to_string()
        }
    };

    let max_turns = opt_u32_field(object, "max_turns")?;

    let raw_avatar = opt_string_field(object, "avatar")?.unwrap_or_default();
    let avatar = raw_avatar.trim();
    if avatar.chars().count() > 64 {
        return Err("An avatar id can be at most 64 characters.".to_string());
    }
    let avatar = if avatar.is_empty() {
        default_avatar()
    } else {
        avatar.to_string()
    };

    let memory_enabled = opt_bool_field(object, "memory_enabled", true)?;

    let raw_notes = opt_string_field(object, "memory_notes")?.unwrap_or_default();
    if raw_notes.chars().count() > MAX_NOTES_CHARS {
        return Err(format!(
            "Profile memory notes can be at most {MAX_NOTES_CHARS} characters."
        ));
    }
    let memory_notes = redact_text(raw_notes.trim());

    let permission_level = match opt_string_field(object, "permission_level")? {
        None => default_permission_level(),
        Some(raw) => {
            let level = raw.trim().to_ascii_lowercase();
            if !CREW_PERMISSION_LEVELS.contains(&level.as_str()) {
                return Err(format!(
                    "Unknown permission level '{level}'. Use one of: ask, edits, auto, full, custom."
                ));
            }
            level
        }
    };

    let allowed_tools =
        clean_import_tool_list(string_list_field(object, "allowed_tools")?, "allowed_tools")?;
    let denied_tools =
        clean_import_tool_list(string_list_field(object, "denied_tools")?, "denied_tools")?;

    let memory_facts = parse_memory_facts(object)?;

    Ok(SanitizedCrewProfile {
        name,
        persona,
        kind,
        provider,
        model,
        dir,
        max_turns,
        avatar,
        memory_enabled,
        memory_notes,
        permission_level,
        allowed_tools,
        denied_tools,
        memory_facts,
    })
}

fn parse_profile_import(
    json: &str,
    dir_override: Option<&str>,
) -> Result<SanitizedCrewProfile, String> {
    if json.len() > MAX_PROFILE_IMPORT_BYTES {
        return Err(format!(
            "Profile import is too large ({} bytes; maximum {}).",
            json.len(),
            MAX_PROFILE_IMPORT_BYTES
        ));
    }
    let root: Value =
        serde_json::from_str(json).map_err(|error| format!("Invalid profile JSON: {error}"))?;
    let object = root
        .as_object()
        .ok_or_else(|| "Profile import must be a JSON object.".to_string())?;
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "Profile import is missing a numeric 'version'.".to_string())?;
    if version != CREW_PROFILE_EXPORT_VERSION as u64 {
        return Err(format!(
            "Unsupported profile import version {version}; expected {CREW_PROFILE_EXPORT_VERSION}."
        ));
    }
    let profile_object = match object.get("profile") {
        Some(Value::Object(inner)) => inner,
        Some(_) => return Err("Field 'profile' must be an object.".to_string()),
        None => object,
    };
    let mut profile = parse_profile_fields(profile_object, dir_override)?;
    if profile.memory_facts.is_empty() && !std::ptr::eq(profile_object, object) {
        profile.memory_facts = parse_memory_facts(object)?;
    }
    Ok(profile)
}

fn parse_backup_import(json: &str) -> Result<Vec<SanitizedCrewProfile>, String> {
    if json.len() > MAX_BACKUP_IMPORT_BYTES {
        return Err(format!(
            "Backup import is too large ({} bytes; maximum {}).",
            json.len(),
            MAX_BACKUP_IMPORT_BYTES
        ));
    }
    let root: Value =
        serde_json::from_str(json).map_err(|error| format!("Invalid backup JSON: {error}"))?;
    let object = root
        .as_object()
        .ok_or_else(|| "Backup import must be a JSON object.".to_string())?;
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "Backup import is missing a numeric 'version'.".to_string())?;
    if version != CREW_BACKUP_EXPORT_VERSION as u64 {
        return Err(format!(
            "Unsupported backup version {version}; expected {CREW_BACKUP_EXPORT_VERSION}."
        ));
    }
    let profiles = object
        .get("profiles")
        .ok_or_else(|| "Backup import is missing 'profiles'.".to_string())?
        .as_array()
        .ok_or_else(|| "Field 'profiles' must be a list.".to_string())?;
    if profiles.len() > MAX_BACKUP_PROFILES {
        return Err(format!(
            "Backup can contain at most {MAX_BACKUP_PROFILES} profiles."
        ));
    }
    let mut out = Vec::with_capacity(profiles.len());
    for (index, item) in profiles.iter().enumerate() {
        let map = item
            .as_object()
            .ok_or_else(|| format!("Backup profile #{} must be an object.", index + 1))?;
        let profile_map = match map.get("profile") {
            Some(Value::Object(inner)) => inner,
            Some(_) => {
                return Err(format!(
                    "Backup profile #{} has a non-object 'profile'.",
                    index + 1
                ))
            }
            None => map,
        };
        let profile = parse_profile_fields(profile_map, None)
            .map_err(|error| format!("Backup profile #{}: {error}", index + 1))?;
        out.push(profile);
    }
    Ok(out)
}

// -- name conflict / duplicate handling -------------------------------------

fn resolve_import_name(base: &str, existing_lower: &HashSet<String>) -> String {
    let base = base.trim();
    if !existing_lower.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    let first = format!("{base} (imported)");
    if !existing_lower.contains(&first.to_lowercase()) {
        return first;
    }
    for suffix in 2..=10_000u32 {
        let candidate = format!("{base} (imported {suffix})");
        if !existing_lower.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    format!("{base} (imported {})", uuid::Uuid::new_v4())
}

fn profile_fingerprint(profile: &SanitizedCrewProfile) -> String {
    json!({
        "name": profile.name.trim().to_lowercase(),
        "persona": profile.persona.trim(),
        "kind": profile.kind.trim().to_lowercase(),
        "provider": profile.provider.as_deref().map(|value| value.trim().to_lowercase()),
        "model": profile.model.as_deref().map(|value| value.trim().to_lowercase()),
        "dir": profile.dir.trim(),
        "max_turns": profile.max_turns,
        "avatar": profile.avatar.trim(),
        "memory_enabled": profile.memory_enabled,
        "memory_notes": profile.memory_notes.trim(),
        "permission_level": profile.permission_level.trim().to_lowercase(),
        "allowed_tools": profile.allowed_tools,
        "denied_tools": profile.denied_tools,
    })
    .to_string()
}

fn bot_fingerprint(bot: &BotProfile) -> String {
    profile_fingerprint(&sanitize_bot_profile(bot, Vec::new()))
}

fn disable_bot_patch() -> Result<BotPatch, String> {
    serde_json::from_value::<BotPatch>(json!({ "enabled": false }))
        .map_err(|error| format!("Could not build the disabled-profile patch: {error}"))
}

fn create_input_from_prepared(
    prepared: &SanitizedCrewProfile,
    name: String,
) -> Result<BotCreateInput, String> {
    serde_json::from_value::<BotCreateInput>(json!({
        "name": name,
        "persona": prepared.persona,
        "kind": prepared.kind,
        "provider": prepared.provider,
        "model": prepared.model,
        "dir": prepared.dir,
        "max_turns": prepared.max_turns,
        "avatar": prepared.avatar,
        "memory_enabled": prepared.memory_enabled,
        "memory_notes": prepared.memory_notes,
        "permission_level": prepared.permission_level,
        "allowed_tools": prepared.allowed_tools,
        "denied_tools": prepared.denied_tools,
    }))
    .map_err(|error| format!("Could not build the imported profile: {error}"))
}

// -- backend abstraction (AppHandle in production, in-memory in tests) ------

trait CrewProfileBackend {
    fn list_profiles(&self) -> Result<Vec<BotProfile>, String>;
    fn create_profile(&self, input: BotCreateInput) -> Result<BotProfile, String>;
    fn update_profile(&self, id: &str, patch: BotPatch) -> Result<BotProfile, String>;
    fn delete_profile(&self, id: &str) -> Result<bool, String>;
    fn remember_fact(
        &self,
        bot_id: &str,
        key: &str,
        value: &str,
        source: &str,
        confidence: f64,
    ) -> Result<(), String>;
}

struct AppHandleBackend {
    app: AppHandle,
}

impl CrewProfileBackend for AppHandleBackend {
    fn list_profiles(&self) -> Result<Vec<BotProfile>, String> {
        bots::list(&self.app)
    }

    fn create_profile(&self, input: BotCreateInput) -> Result<BotProfile, String> {
        bots::create(&self.app, input)
    }

    fn update_profile(&self, id: &str, patch: BotPatch) -> Result<BotProfile, String> {
        bots::update(&self.app, id, patch)
    }

    fn delete_profile(&self, id: &str) -> Result<bool, String> {
        bots::bot_delete(self.app.clone(), id.to_string())
    }

    fn remember_fact(
        &self,
        bot_id: &str,
        key: &str,
        value: &str,
        source: &str,
        confidence: f64,
    ) -> Result<(), String> {
        crate::agent::crew_memory::crew_memory_remember(
            self.app.clone(),
            bot_id.to_string(),
            key.to_string(),
            value.to_string(),
            Some(source.to_string()),
            Some(confidence),
        )
        .map(|_| ())
    }
}

fn import_profile_into_backend(
    backend: &dyn CrewProfileBackend,
    prepared: SanitizedCrewProfile,
    existing: &mut Vec<BotProfile>,
    skip_duplicates: bool,
) -> Result<Option<BotProfile>, String> {
    if skip_duplicates {
        let fingerprint = profile_fingerprint(&prepared);
        if existing
            .iter()
            .any(|bot| bot_fingerprint(bot) == fingerprint)
        {
            return Ok(None);
        }
    }
    let existing_lower: HashSet<String> = existing
        .iter()
        .map(|bot| bot.name.trim().to_lowercase())
        .collect();
    let resolved_name = resolve_import_name(&prepared.name, &existing_lower);
    let input = create_input_from_prepared(&prepared, resolved_name)?;
    let created = backend.create_profile(input)?;
    let patch = disable_bot_patch()?;
    let disabled = match backend.update_profile(&created.id, patch) {
        Ok(profile) => profile,
        Err(error) => {
            let _ = backend.delete_profile(&created.id);
            return Err(format!("Could not finish importing the profile: {error}"));
        }
    };
    if prepared.memory_enabled {
        for fact in prepared.memory_facts.iter().take(MAX_IMPORTED_FACTS) {
            // Best effort: a failed fact write must not undo a valid profile import.
            let _ = backend.remember_fact(
                &disabled.id,
                &fact.key,
                &fact.value,
                "import",
                fact.confidence,
            );
        }
    }
    existing.push(disabled.clone());
    Ok(Some(disabled))
}

// -- defensive SQLite reads --------------------------------------------------

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn read_memory_facts_conn(conn: &Connection, bot_id: &str) -> Vec<SanitizedCrewMemoryFact> {
    if !table_exists(conn, "crew_memory_facts") {
        return Vec::new();
    }
    let Ok(mut stmt) = conn.prepare(
        "SELECT key, value, source, provenance, confidence, scope, verified, updated_at_ms \
           FROM crew_memory_facts \
          WHERE bot_id = ?1 \
          ORDER BY updated_at_ms DESC, key ASC",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params![bot_id], |row| {
        let key: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
        let value: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let source: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
        let provenance: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
        let confidence: f64 = row.get::<_, Option<f64>>(4)?.unwrap_or(0.0);
        let scope: String = row.get::<_, Option<String>>(5)?.unwrap_or_default();
        let verified: i64 = row.get::<_, Option<i64>>(6)?.unwrap_or(0);
        let updated_at_ms: i64 = row.get::<_, Option<i64>>(7)?.unwrap_or(0);
        Ok(SanitizedCrewMemoryFactRow {
            key,
            value,
            source,
            provenance,
            confidence,
            scope,
            verified: verified != 0,
            updated_at_ms,
        })
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows.flatten().take(1000) {
        out.push(SanitizedCrewMemoryFact {
            key: crate::agent::crew_memory::normalize_crew_memory_key(&row.key),
            value: truncate_chars(&redact_text(row.value.trim()), MAX_FACT_VALUE_CHARS),
            source: truncate_chars(row.source.trim(), 64),
            provenance: truncate_chars(row.provenance.trim(), 128),
            confidence: if row.confidence.is_finite() {
                row.confidence.clamp(0.0, 1.0)
            } else {
                0.0
            },
            scope: truncate_chars(row.scope.trim(), 64),
            verified: row.verified,
            updated_at_ms: row.updated_at_ms,
        });
    }
    out.retain(|fact| !fact.key.is_empty() && !fact.value.trim().is_empty());
    out
}

struct SanitizedCrewMemoryFactRow {
    key: String,
    value: String,
    source: String,
    provenance: String,
    confidence: f64,
    scope: String,
    verified: bool,
    updated_at_ms: i64,
}

fn count_rows(conn: &Connection, table: &str, sql: &str, bot_id: &str) -> u64 {
    if !table_exists(conn, table) {
        return 0;
    }
    conn.query_row(sql, params![bot_id], |row| row.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as u64
}

fn last_task_error_conn(conn: &Connection, bot_id: &str) -> Option<String> {
    if !table_exists(conn, "haru_crew_tasks") {
        return None;
    }
    conn.query_row(
        "SELECT error FROM haru_crew_tasks \
          WHERE bot_id = ?1 AND error IS NOT NULL AND TRIM(error) <> '' \
          ORDER BY COALESCE(ended_at_ms, started_at_ms, created_at_ms, 0) DESC, rowid DESC \
          LIMIT 1",
        params![bot_id],
        |row| row.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
    .map(|error| truncate_chars(&redact_text(error.trim()), MAX_DIAGNOSTIC_TEXT_CHARS))
}

fn last_task_run_ms_conn(conn: &Connection, bot_id: &str) -> Option<i64> {
    if !table_exists(conn, "haru_crew_tasks") {
        return None;
    }
    conn.query_row(
        "SELECT MAX(COALESCE(ended_at_ms, started_at_ms, created_at_ms)) \
           FROM haru_crew_tasks WHERE bot_id = ?1",
        params![bot_id],
        |row| row.get::<_, Option<i64>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
}

fn last_blocked_audit_conn(conn: &Connection, bot_id: &str) -> (Option<i64>, Option<String>) {
    if !table_exists(conn, "crew_audit_log") {
        return (None, None);
    }
    conn.query_row(
        "SELECT created_at_ms, reason FROM crew_audit_log \
          WHERE bot_id = ?1 AND decision = 'blocked' \
          ORDER BY created_at_ms DESC, rowid DESC \
          LIMIT 1",
        params![bot_id],
        |row| {
            let at: Option<i64> = row.get(0)?;
            let reason: Option<String> = row.get(1)?;
            Ok((at, reason))
        },
    )
    .optional()
    .ok()
    .flatten()
    .map(|(at, reason)| {
        (
            at,
            reason
                .map(|value| truncate_chars(&redact_text(value.trim()), MAX_DIAGNOSTIC_TEXT_CHARS)),
        )
    })
    .unwrap_or((None, None))
}

fn probe_provider(provider: Option<&str>) -> ProviderProbeResult {
    let Some(provider) = provider.map(str::trim).filter(|value| !value.is_empty()) else {
        return ProviderProbeResult {
            available: None,
            status: "unset".to_string(),
        };
    };
    let normalized = provider.to_ascii_lowercase();
    let known = crate::provider_models::preset(&normalized).is_some();
    match crate::provider_store::get_credential(&normalized) {
        Some(credential) => {
            let available = credential.availability.is_available();
            let status = if available {
                "available".to_string()
            } else {
                credential.availability.as_str().to_string()
            };
            ProviderProbeResult {
                available: Some(available),
                status,
            }
        }
        None => ProviderProbeResult {
            available: Some(false),
            status: if known {
                "missing_credential".to_string()
            } else {
                "unknown_provider".to_string()
            },
        },
    }
}

fn diagnostics_from_conn(
    conn: &Connection,
    bot: &BotProfile,
    provider_probe: &ProviderProbeResult,
) -> Result<CrewDiagnostics, String> {
    let dir = bot.dir.trim().to_string();
    let dir_exists = !dir.is_empty() && Path::new(&dir).is_dir();

    let tasks_total = count_rows(
        conn,
        "haru_crew_tasks",
        "SELECT COUNT(*) FROM haru_crew_tasks WHERE bot_id = ?1",
        &bot.id,
    );
    let tasks_running = count_rows(
        conn,
        "haru_crew_tasks",
        "SELECT COUNT(*) FROM haru_crew_tasks WHERE bot_id = ?1 AND status IN ('running', 'queued')",
        &bot.id,
    );
    let tasks_failed = count_rows(
        conn,
        "haru_crew_tasks",
        "SELECT COUNT(*) FROM haru_crew_tasks WHERE bot_id = ?1 AND status = 'failed'",
        &bot.id,
    );
    let task_failure_rate = if tasks_total == 0 {
        0.0
    } else {
        tasks_failed as f64 / tasks_total as f64
    };
    let last_task_error = last_task_error_conn(conn, &bot.id);
    let last_run_at_ms = bot
        .last_run_at_ms
        .into_iter()
        .chain(last_task_run_ms_conn(conn, &bot.id))
        .max();

    let memory_count = count_rows(
        conn,
        "crew_memory_facts",
        "SELECT COUNT(*) FROM crew_memory_facts WHERE bot_id = ?1",
        &bot.id,
    );
    let audit_count = count_rows(
        conn,
        "crew_audit_log",
        "SELECT COUNT(*) FROM crew_audit_log WHERE bot_id = ?1",
        &bot.id,
    );
    let (audit_last_blocked_at_ms, audit_last_blocked_reason) =
        last_blocked_audit_conn(conn, &bot.id);

    let permission_level = {
        let level = bot.permission_level.trim().to_ascii_lowercase();
        if level.is_empty() {
            default_permission_level()
        } else {
            level
        }
    };

    let mut issues = Vec::new();
    if !bot.enabled {
        issues.push("Crew member is disabled.".to_string());
    }
    if dir.is_empty() {
        issues.push("Working directory is not set.".to_string());
    } else if !dir_exists {
        issues.push(format!("Working directory does not exist: {dir}"));
    }
    if let Some(provider) = bot
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        match provider_probe.available {
            Some(true) => {}
            Some(false) => {
                let message = match provider_probe.status.as_str() {
                    "missing_credential" => format!(
                        "Provider '{provider}' is not configured: no saved credential was found."
                    ),
                    "unknown_provider" => format!(
                        "Provider '{provider}' is not recognized and has no saved credential."
                    ),
                    other => format!("Provider '{provider}' is unavailable ({other})."),
                };
                issues.push(message);
            }
            None => {
                if provider_probe.status != "unset" {
                    issues.push(format!(
                        "Provider '{provider}' availability is unknown ({}).",
                        provider_probe.status
                    ));
                }
            }
        }
    }
    if tasks_total >= 2 && tasks_failed * 2 >= tasks_total {
        issues.push(format!(
            "High task failure rate: {tasks_failed} of {tasks_total} tasks failed."
        ));
    }
    if bot.memory_enabled && memory_count == 0 {
        issues.push("No Crew memory facts are stored for this member.".to_string());
    }
    if tasks_total == 0 && last_run_at_ms.is_none() {
        issues.push("No tasks have been run yet.".to_string());
    }

    Ok(CrewDiagnostics {
        bot_id: bot.id.clone(),
        name: redact_text(bot.name.trim()),
        enabled: bot.enabled,
        dir,
        dir_exists,
        provider: bot.provider.clone(),
        model: bot.model.clone(),
        provider_available: provider_probe.available,
        provider_status: provider_probe.status.clone(),
        tasks_total,
        tasks_running,
        tasks_failed,
        task_failure_rate,
        last_task_error,
        last_run_at_ms,
        memory_enabled: bot.memory_enabled,
        memory_count,
        audit_count,
        audit_last_blocked_at_ms,
        audit_last_blocked_reason,
        permission_level,
        allowed_tools_count: bot.allowed_tools.len(),
        denied_tools_count: bot.denied_tools.len(),
        issues,
    })
}

// -- Tauri commands ----------------------------------------------------------

/// Export one Crew profile as sanitized, pretty JSON (version 1).
#[tauri::command]
pub fn crew_profile_export(app_handle: AppHandle, bot_id: String) -> Result<String, String> {
    let bot = bots::find_bot(&app_handle, &bot_id)?;
    let conn = crate::db::get_global_db_connection(&app_handle)?;
    let facts = read_memory_facts_conn(&conn, &bot.id);
    profile_export_json(&bot, facts, now_ms())
}

/// Import one sanitized Crew profile. Imported profiles start disabled.
#[tauri::command]
pub fn crew_profile_import(
    app_handle: AppHandle,
    json: String,
    dir: Option<String>,
) -> Result<BotProfile, String> {
    let prepared = parse_profile_import(&json, dir.as_deref())?;
    let backend = AppHandleBackend { app: app_handle };
    let mut existing = backend.list_profiles()?;
    import_profile_into_backend(&backend, prepared, &mut existing, false)?
        .ok_or_else(|| "Profile import was skipped.".to_string())
}

/// Export every Crew profile as a sanitized backup document (version 1).
#[tauri::command]
pub fn crew_backup_export(app_handle: AppHandle) -> Result<String, String> {
    let bots_list = bots::list(&app_handle)?;
    let conn = crate::db::get_global_db_connection(&app_handle)?;
    let profiles = bots_list
        .iter()
        .map(|bot| {
            let facts = read_memory_facts_conn(&conn, &bot.id);
            sanitize_bot_profile(bot, facts)
        })
        .collect();
    backup_export_json(profiles, now_ms())
}

/// Import a sanitized backup document. Duplicates are skipped, name conflicts
/// are suffixed, every imported profile is disabled, and the count is returned.
#[tauri::command]
pub fn crew_backup_import(app_handle: AppHandle, json: String) -> Result<usize, String> {
    let profiles = parse_backup_import(&json)?;
    let backend = AppHandleBackend { app: app_handle };
    let mut existing = backend.list_profiles()?;
    let mut imported = 0usize;
    for profile in profiles {
        if import_profile_into_backend(&backend, profile, &mut existing, true)?.is_some() {
            imported += 1;
        }
    }
    Ok(imported)
}

/// Per-crew diagnostic/sentinel summary. Best effort and secret-free.
#[tauri::command]
pub fn crew_diagnostics(app_handle: AppHandle, bot_id: String) -> Result<CrewDiagnostics, String> {
    let bot = bots::find_bot(&app_handle, &bot_id)?;
    let conn = crate::db::get_global_db_connection(&app_handle)?;
    let probe = probe_provider(bot.provider.as_deref());
    diagnostics_from_conn(&conn, &bot, &probe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn sample_bot() -> BotProfile {
        BotProfile {
            id: "bot-1".to_string(),
            name: "Alpha".to_string(),
            persona: "Helpful release bot.".to_string(),
            kind: "general".to_string(),
            provider: Some("openai".to_string()),
            model: Some("gpt-4o".to_string()),
            effort: None,
            variant: None,
            fallback_models: Vec::new(),
            dir: "/tmp/alpha".to_string(),
            thread_id: Some("thread-secret-123".to_string()),
            max_turns: Some(12),
            enabled: true,
            created_at_ms: 100,
            updated_at_ms: 200,
            last_run_at_ms: Some(300),
            avatar: "nova-idle".to_string(),
            memory_enabled: true,
            memory_notes: "Use the release checklist.".to_string(),
            permission_level: "edits".to_string(),
            allowed_tools: vec!["view_file".to_string(), "Run_Command".to_string()],
            denied_tools: vec!["shell".to_string()],
        }
    }

    fn valid_profile_json(name: &str, dir: &str) -> String {
        json!({
            "version": 1,
            "exported_at_ms": 123,
            "name": name,
            "persona": "Imported persona.",
            "kind": "general",
            "provider": "openai",
            "model": "gpt-4o",
            "dir": dir,
            "max_turns": 8,
            "avatar": "nova-idle",
            "memory_enabled": true,
            "memory_notes": "Keep notes.",
            "permission_level": "full",
            "allowed_tools": ["view_file"],
            "denied_tools": ["run_command"],
            "thread_id": "thread-should-be-ignored",
            "session_id": "session-should-be-ignored",
            "enabled": true,
            "memory_facts": [
                { "key": "Release Cadence", "value": "Fridays", "confidence": 0.9, "verified": true }
            ]
        })
        .to_string()
    }

    fn diagnostics_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(
            "CREATE TABLE haru_crew_tasks (
               id TEXT PRIMARY KEY,
               bot_id TEXT NOT NULL,
               status TEXT NOT NULL,
               error TEXT,
               created_at_ms INTEGER,
               started_at_ms INTEGER,
               ended_at_ms INTEGER
             );
             CREATE TABLE crew_memory_facts (
               id TEXT PRIMARY KEY,
               bot_id TEXT NOT NULL,
               key TEXT NOT NULL,
               value TEXT NOT NULL,
               source TEXT NOT NULL DEFAULT 'user',
               provenance TEXT NOT NULL DEFAULT '',
               confidence REAL NOT NULL DEFAULT 0.7,
               scope TEXT NOT NULL DEFAULT 'crew',
               verified INTEGER NOT NULL DEFAULT 0,
               created_at_ms INTEGER NOT NULL,
               updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE crew_audit_log (
               id TEXT PRIMARY KEY,
               bot_id TEXT NOT NULL,
               decision TEXT NOT NULL,
               reason TEXT,
               created_at_ms INTEGER NOT NULL
             );",
        )
        .expect("schema");
        conn
    }

    #[derive(Default)]
    struct FakeBackend {
        profiles: RefCell<Vec<BotProfile>>,
        facts: RefCell<Vec<(String, String, String, String, f64)>>,
        next_id: Cell<usize>,
    }

    impl FakeBackend {
        fn with_profiles(profiles: Vec<BotProfile>) -> Self {
            let next = profiles.len();
            Self {
                profiles: RefCell::new(profiles),
                facts: RefCell::new(Vec::new()),
                next_id: Cell::new(next),
            }
        }
    }

    impl CrewProfileBackend for FakeBackend {
        fn list_profiles(&self) -> Result<Vec<BotProfile>, String> {
            Ok(self.profiles.borrow().clone())
        }

        fn create_profile(&self, input: BotCreateInput) -> Result<BotProfile, String> {
            let mut profiles = self.profiles.borrow_mut();
            if profiles
                .iter()
                .any(|bot| bot.name.eq_ignore_ascii_case(input.name.trim()))
            {
                return Err(format!("A bot named '{}' already exists.", input.name));
            }
            let next = self.next_id.get() + 1;
            self.next_id.set(next);
            let now = 1_000 + next as i64;
            let avatar = if input.avatar.trim().is_empty() {
                "nova-idle".to_string()
            } else {
                input.avatar.trim().to_string()
            };
            let profile = BotProfile {
                id: format!("bot-test-{next}"),
                name: input.name.trim().to_string(),
                persona: input.persona.trim().to_string(),
                kind: if input.kind.trim().is_empty() {
                    "general".to_string()
                } else {
                    input.kind.trim().to_ascii_lowercase()
                },
                provider: input.provider,
                model: input.model,
                effort: input.effort,
                variant: input.variant,
                fallback_models: input.fallback_models,
                dir: input.dir.trim().to_string(),
                thread_id: None,
                max_turns: input.max_turns,
                // Mirrors bots::create, which always creates enabled profiles;
                // the import path must explicitly disable it afterwards.
                enabled: true,
                created_at_ms: now,
                updated_at_ms: now,
                last_run_at_ms: None,
                avatar,
                memory_enabled: input.memory_enabled,
                memory_notes: input.memory_notes.trim().to_string(),
                permission_level: input.permission_level.trim().to_ascii_lowercase(),
                allowed_tools: input.allowed_tools,
                denied_tools: input.denied_tools,
            };
            profiles.push(profile.clone());
            Ok(profile)
        }

        fn update_profile(&self, id: &str, patch: BotPatch) -> Result<BotProfile, String> {
            let mut profiles = self.profiles.borrow_mut();
            let bot = profiles
                .iter_mut()
                .find(|bot| bot.id == id)
                .ok_or_else(|| format!("Bot '{id}' not found."))?;
            if let Some(enabled) = patch.enabled {
                bot.enabled = enabled;
            }
            if let Some(name) = patch.name {
                bot.name = name;
            }
            Ok(bot.clone())
        }

        fn delete_profile(&self, id: &str) -> Result<bool, String> {
            let mut profiles = self.profiles.borrow_mut();
            let before = profiles.len();
            profiles.retain(|bot| bot.id != id);
            Ok(profiles.len() < before)
        }

        fn remember_fact(
            &self,
            bot_id: &str,
            key: &str,
            value: &str,
            source: &str,
            confidence: f64,
        ) -> Result<(), String> {
            self.facts.borrow_mut().push((
                bot_id.to_string(),
                key.to_string(),
                value.to_string(),
                source.to_string(),
                confidence,
            ));
            Ok(())
        }
    }

    #[test]
    fn profile_export_is_sanitized_and_has_no_secrets_or_thread_ids() {
        let mut bot = sample_bot();
        bot.persona = "Helpful bot; api_key=super-secret-value".to_string();
        bot.memory_notes = "token=another-secret-value".to_string();
        let facts = vec![SanitizedCrewMemoryFact {
            key: "deploy".to_string(),
            value: "bearer abcdefghijklmnop".to_string(),
            source: "user".to_string(),
            provenance: "user:trusted".to_string(),
            confidence: 0.9,
            scope: "crew".to_string(),
            verified: true,
            updated_at_ms: 42,
        }];
        let text = profile_export_json(&bot, facts, 999).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["exported_at_ms"], 999);
        assert_eq!(value["name"], "Alpha");
        assert_eq!(value["provider"], "openai");
        assert_eq!(value["model"], "gpt-4o");
        assert_eq!(value["max_turns"], 12);
        assert_eq!(value["permission_level"], "edits");
        assert_eq!(value["allowed_tools"], json!(["view_file", "run_command"]));
        assert_eq!(value["memory_facts"][0]["key"], "deploy");

        for forbidden in [
            "thread_id",
            "session_id",
            "api_key",
            "token",
            "credentials",
            "password",
        ] {
            assert!(
                !value.as_object().unwrap().contains_key(forbidden),
                "export must not contain key {forbidden}"
            );
        }
        for secret in [
            "thread-secret-123",
            "super-secret-value",
            "another-secret-value",
            "abcdefghijklmnop",
        ] {
            assert!(
                !text.contains(secret),
                "export leaked secret text {secret}: {text}"
            );
        }
    }

    #[test]
    fn profile_import_validates_version_permission_size_and_dir() {
        assert!(parse_profile_import("not json", None).is_err());

        let mut doc: Value = serde_json::from_str(&valid_profile_json("Alpha", "/tmp/a")).unwrap();
        doc["version"] = json!(2);
        assert!(parse_profile_import(&doc.to_string(), None).is_err());

        let mut doc: Value = serde_json::from_str(&valid_profile_json("Alpha", "/tmp/a")).unwrap();
        doc["permission_level"] = json!("root");
        let error = parse_profile_import(&doc.to_string(), None).unwrap_err();
        assert!(error.contains("permission level"), "{error}");

        let mut doc: Value = serde_json::from_str(&valid_profile_json("Alpha", "")).unwrap();
        assert!(parse_profile_import(&doc.to_string(), None).is_err());
        doc["dir"] = json!("/tmp/a");
        assert!(parse_profile_import(&doc.to_string(), None).is_ok());

        let oversized = " ".repeat(MAX_PROFILE_IMPORT_BYTES + 1);
        assert!(parse_profile_import(&oversized, None).is_err());

        let parsed =
            parse_profile_import(&valid_profile_json("Alpha", "/tmp/a"), Some("/override"))
                .unwrap();
        assert_eq!(parsed.dir, "/override");
        assert_eq!(parsed.name, "Alpha");
        assert_eq!(parsed.permission_level, "full");
        assert_eq!(parsed.allowed_tools, vec!["view_file"]);
        assert_eq!(parsed.denied_tools, vec!["run_command"]);
        assert_eq!(parsed.memory_facts.len(), 1);
        assert_eq!(parsed.memory_facts[0].key, "release-cadence");
        assert_eq!(parsed.memory_facts[0].source, "import");
        assert!(!parsed.memory_facts[0].verified);
    }

    #[test]
    fn name_conflicts_are_suffixed() {
        let existing: HashSet<String> = ["alpha".to_string()].into_iter().collect();
        assert_eq!(resolve_import_name("Alpha", &existing), "Alpha (imported)");
        let existing: HashSet<String> = ["alpha".to_string(), "alpha (imported)".to_string()]
            .into_iter()
            .collect();
        assert_eq!(
            resolve_import_name("Alpha", &existing),
            "Alpha (imported 2)"
        );
        assert_eq!(resolve_import_name("Beta", &existing), "Beta");
    }

    #[test]
    fn import_creates_disabled_profile_with_suffix_and_imports_facts() {
        let backend = FakeBackend::with_profiles(vec![sample_bot()]);
        let mut existing = backend.list_profiles().unwrap();
        let prepared = parse_profile_import(&valid_profile_json("Alpha", "/tmp/a"), None).unwrap();
        let imported = import_profile_into_backend(&backend, prepared, &mut existing, false)
            .unwrap()
            .expect("imported");
        assert_eq!(imported.name, "Alpha (imported)");
        assert!(!imported.enabled, "imported profiles start disabled");
        assert!(backend
            .profiles
            .borrow()
            .iter()
            .find(|bot| bot.id == imported.id)
            .is_some_and(|bot| !bot.enabled));
        {
            let facts = backend.facts.borrow();
            assert_eq!(facts.len(), 1);
            assert_eq!(facts[0].0, imported.id);
            assert_eq!(facts[0].1, "release-cadence");
            assert_eq!(facts[0].3, "import");
        }

        // A second import gets the next suffix and stays disabled.
        let prepared = parse_profile_import(&valid_profile_json("Alpha", "/tmp/a"), None).unwrap();
        let second = import_profile_into_backend(&backend, prepared, &mut existing, false)
            .unwrap()
            .expect("imported");
        assert_eq!(second.name, "Alpha (imported 2)");
        assert!(!second.enabled);
    }

    #[test]
    fn import_skips_facts_when_memory_is_disabled() {
        let backend = FakeBackend::default();
        let mut existing = Vec::new();
        let mut doc: Value =
            serde_json::from_str(&valid_profile_json("Memoryless", "/tmp/m")).unwrap();
        doc["memory_enabled"] = json!(false);
        let prepared = parse_profile_import(&doc.to_string(), None).unwrap();
        let imported = import_profile_into_backend(&backend, prepared, &mut existing, false)
            .unwrap()
            .expect("imported");
        assert!(!imported.enabled);
        assert!(!imported.memory_enabled);
        assert!(backend.facts.borrow().is_empty());
    }

    #[test]
    fn backup_roundtrip_skips_duplicates_suffixes_conflicts_and_bounds_profiles() {
        let mut existing_bot = sample_bot();
        existing_bot.name = "Alpha".to_string();
        existing_bot.persona = "Helpful release bot.".to_string();
        existing_bot.dir = "/tmp/alpha".to_string();

        let duplicate = sanitize_bot_profile(&existing_bot, Vec::new());
        let conflict = SanitizedCrewProfile {
            name: "Beta".to_string(),
            persona: "A different beta.".to_string(),
            kind: "general".to_string(),
            provider: None,
            model: None,
            dir: "/tmp/beta".to_string(),
            max_turns: None,
            avatar: "nova-idle".to_string(),
            memory_enabled: true,
            memory_notes: String::new(),
            permission_level: "edits".to_string(),
            allowed_tools: Vec::new(),
            denied_tools: Vec::new(),
            memory_facts: Vec::new(),
        };
        let backup = backup_export_json(vec![duplicate, conflict.clone()], 555).unwrap();
        let parsed: Value = serde_json::from_str(&backup).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(parsed["exported_at_ms"], 555);
        assert_eq!(parsed["profiles"].as_array().unwrap().len(), 2);
        assert!(!backup.contains("thread-secret-123"));

        let backend = FakeBackend::with_profiles(vec![existing_bot, {
            let mut bot = sample_bot();
            bot.id = "bot-2".to_string();
            bot.name = "Beta".to_string();
            bot.persona = "Existing beta.".to_string();
            bot.dir = "/tmp/beta".to_string();
            bot
        }]);
        let mut existing = backend.list_profiles().unwrap();
        let profiles = parse_backup_import(&backup).unwrap();
        let mut imported = 0usize;
        for profile in profiles {
            if import_profile_into_backend(&backend, profile, &mut existing, true)
                .unwrap()
                .is_some()
            {
                imported += 1;
            }
        }
        assert_eq!(imported, 1, "duplicate profile skipped, conflict imported");
        let stored = backend.profiles.borrow();
        let beta_imported = stored
            .iter()
            .find(|bot| bot.name == "Beta (imported)")
            .expect("suffixed beta");
        assert!(!beta_imported.enabled);

        let too_many = json!({
            "version": 1,
            "exported_at_ms": 1,
            "profiles": vec![json!({ "name": "x", "dir": "/tmp/x" }); MAX_BACKUP_PROFILES + 1]
        });
        assert!(parse_backup_import(&too_many.to_string()).is_err());

        let bad_version = json!({ "version": 9, "profiles": [] });
        assert!(parse_backup_import(&bad_version.to_string()).is_err());
    }

    #[test]
    fn diagnostics_shape_issues_and_secret_redaction() {
        let conn = diagnostics_conn();
        let bot = BotProfile {
            id: "bot-diag".to_string(),
            name: "Diag".to_string(),
            persona: "Diag persona".to_string(),
            kind: "general".to_string(),
            provider: Some("openai".to_string()),
            model: Some("gpt-4o".to_string()),
            effort: None,
            variant: None,
            fallback_models: Vec::new(),
            dir: "/definitely/not/a/real/haru/test/dir".to_string(),
            thread_id: Some("thread-secret".to_string()),
            max_turns: None,
            enabled: false,
            created_at_ms: 1,
            updated_at_ms: 2,
            last_run_at_ms: Some(50),
            avatar: "nova-idle".to_string(),
            memory_enabled: true,
            memory_notes: String::new(),
            permission_level: "custom".to_string(),
            allowed_tools: vec!["view_file".to_string()],
            denied_tools: vec!["run_command".to_string(), "shell".to_string()],
        };
        conn.execute_batch(
            "INSERT INTO haru_crew_tasks (id, bot_id, status, error, created_at_ms, started_at_ms, ended_at_ms)
             VALUES
               ('t1', 'bot-diag', 'failed', 'boom api_key=task-secret', 10, 10, 20),
               ('t2', 'bot-diag', 'failed', 'second failure', 30, 30, 40),
               ('t3', 'bot-diag', 'running', NULL, 60, 60, NULL),
               ('t4', 'bot-diag', 'completed', NULL, 70, 70, 80),
               ('other', 'bot-other', 'failed', 'other error', 90, 90, 95);
             INSERT INTO crew_audit_log (id, bot_id, decision, reason, created_at_ms)
             VALUES
               ('a1', 'bot-diag', 'blocked', 'blocked because password=audit-secret', 100),
               ('a2', 'bot-diag', 'allowed', 'ok', 110),
               ('a3', 'bot-other', 'blocked', 'other', 120);",
        )
        .unwrap();

        let probe = ProviderProbeResult {
            available: Some(false),
            status: "missing_credential".to_string(),
        };
        let diagnostics = diagnostics_from_conn(&conn, &bot, &probe).unwrap();
        assert_eq!(diagnostics.bot_id, "bot-diag");
        assert!(!diagnostics.enabled);
        assert!(!diagnostics.dir_exists);
        assert_eq!(diagnostics.provider_available, Some(false));
        assert_eq!(diagnostics.provider_status, "missing_credential");
        assert_eq!(diagnostics.tasks_total, 4);
        assert_eq!(diagnostics.tasks_running, 1);
        assert_eq!(diagnostics.tasks_failed, 2);
        assert!((diagnostics.task_failure_rate - 0.5).abs() < f64::EPSILON);
        assert_eq!(
            diagnostics.last_task_error.as_deref(),
            Some("second failure")
        );
        assert_eq!(diagnostics.last_run_at_ms, Some(80));
        assert_eq!(diagnostics.memory_count, 0);
        assert_eq!(diagnostics.audit_count, 2);
        assert_eq!(diagnostics.audit_last_blocked_at_ms, Some(100));
        assert_eq!(diagnostics.permission_level, "custom");
        assert_eq!(diagnostics.allowed_tools_count, 1);
        assert_eq!(diagnostics.denied_tools_count, 2);
        assert!(diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("disabled")));
        assert!(diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("Working directory")));
        assert!(diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("Provider 'openai'")));
        assert!(diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("failure rate")));
        assert!(diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("memory facts")));
        assert!(!diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("No tasks have been run")));

        let text = serde_json::to_string(&diagnostics).unwrap();
        assert!(text.contains("\"bot_id\""));
        assert!(text.contains("\"provider_available\""));
        assert!(text.contains("\"tasks_total\""));
        assert!(text.contains("\"memory_count\""));
        assert!(text.contains("\"audit_count\""));
        assert!(text.contains("\"issues\""));
        assert!(!text.contains("thread-secret"));
        assert!(!text.contains("audit-secret"));
    }

    #[test]
    fn diagnostics_is_defensive_when_crew_tables_are_missing() {
        let conn = Connection::open_in_memory().unwrap();
        let mut bot = sample_bot();
        bot.id = "bot-fresh".to_string();
        bot.provider = None;
        bot.last_run_at_ms = None;
        bot.memory_enabled = true;
        let probe = ProviderProbeResult {
            available: None,
            status: "unset".to_string(),
        };
        let diagnostics = diagnostics_from_conn(&conn, &bot, &probe).unwrap();
        assert_eq!(diagnostics.tasks_total, 0);
        assert_eq!(diagnostics.memory_count, 0);
        assert_eq!(diagnostics.audit_count, 0);
        assert!(diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("No tasks have been run")));
        assert!(diagnostics
            .issues
            .iter()
            .any(|issue| issue.contains("memory facts")));
    }

    #[test]
    fn memory_facts_are_read_defensively_and_redacted() {
        let conn = diagnostics_conn();
        conn.execute_batch(
            "INSERT INTO crew_memory_facts
               (id, bot_id, key, value, source, provenance, confidence, scope, verified, created_at_ms, updated_at_ms)
             VALUES
               ('m1', 'bot-1', 'Release Cadence', 'Fridays with token=fact-secret', 'user', 'user:trusted', 0.9, 'crew', 1, 1, 2);",
        )
        .unwrap();
        let facts = read_memory_facts_conn(&conn, "bot-1");
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].key, "release-cadence");
        assert!(!facts[0].value.contains("fact-secret"));
        assert!(facts[0].value.contains("[REDACTED]"));
        assert!(read_memory_facts_conn(&Connection::open_in_memory().unwrap(), "bot-1").is_empty());
    }
}
