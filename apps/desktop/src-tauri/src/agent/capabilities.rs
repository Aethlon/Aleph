//! Generative Capability Engine: durable, versioned capabilities (tools,
//! scripts, extensions, skills and templates) stored additively in the
//! user-global HARU database.
//!
//! Lifecycle:
//!   candidate --validate--> validated --promote--> promoted
//!       ^                       |                     |
//!       +----- content change --+------ disable/reject/rollback
//!
//! Validation checks the schema JSON and, for `script`/`tool` capabilities
//! written in JavaScript/TypeScript, runs a syntax check through Node on a
//! temporary file (`node --check`; TypeScript is stripped with Node's built-in
//! `stripTypeScriptTypes` first). No script code is executed during validation.
//!
//! Execution (`capability_run`) reuses the existing Code Mode runner
//! (`crate::agent_tools::code_mode::run`): Node runs with the Code Mode
//! permission model, an isolated environment, a bounded timeout and a host
//! callback that rejects every tool call. Capabilities therefore get no host
//! tools, credentials or network access. Input is exposed to the script as
//! `globalThis.__HARU_CAPABILITY_INPUT__`. Kinds/languages without a runtime
//! return an honest structured `runtime execution unavailable` result.
//!
//! No secrets are stored: obvious token-like literals are rejected on create,
//! update and validation, and exports redact any legacy matches.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;
use uuid::Uuid;

pub const MAX_SOURCE_BYTES: usize = 256 * 1024;
pub const MAX_SCHEMA_BYTES: usize = 64 * 1024;
pub const MAX_TESTS_BYTES: usize = 64 * 1024;
pub const MAX_DESCRIPTION_BYTES: usize = 16 * 1024;
pub const MAX_ENTRYPOINT_BYTES: usize = 256;
pub const MAX_PROVENANCE_BYTES: usize = 512;
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_EPISODE_ID_BYTES: usize = 128;
pub const MAX_SOURCE_EPISODES: usize = 32;
pub const MAX_RUN_OUTPUT_BYTES: usize = 32 * 1024;
pub const MAX_RUN_INPUT_BYTES: usize = 32 * 1024;
pub const MAX_RUN_ERROR_BYTES: usize = 8 * 1024;
pub const MAX_RUNS_PER_CAPABILITY: i64 = 50;
pub const CAPABILITY_RUN_TIMEOUT_SECS: u64 = 15;

pub const CAPABILITY_KINDS: &[&str] = &["tool", "script", "extension", "skill", "template"];
pub const CAPABILITY_STATUSES: &[&str] =
    &["candidate", "validated", "promoted", "disabled", "rejected"];

const CAP_COLS: &str = "id, name, kind, description, schema_json, source, language, entrypoint, version, status, validation_json, tests_json, provenance, source_episode_ids_json, scope, created_at_ms, updated_at_ms";

/// A stored capability definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capability {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub description: String,
    pub schema_json: String,
    pub source: String,
    pub language: String,
    pub entrypoint: String,
    pub version: i64,
    pub status: String,
    #[serde(default)]
    pub validation_json: Option<String>,
    #[serde(default)]
    pub tests_json: Option<String>,
    pub provenance: String,
    #[serde(default)]
    pub source_episode_ids: Vec<String>,
    pub scope: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Input for creating a new capability candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityCreateInput {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, alias = "schemaJson")]
    pub schema_json: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub entrypoint: String,
    #[serde(default, alias = "testsJson")]
    pub tests_json: Option<String>,
    #[serde(default)]
    pub provenance: String,
    #[serde(default, alias = "sourceEpisodeIds")]
    pub source_episode_ids: Vec<String>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// Sparse update patch. Absent fields leave the stored value alone; an empty
/// string clears optional text fields such as `tests_json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CapabilityPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, alias = "schemaJson")]
    pub schema_json: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub entrypoint: Option<String>,
    #[serde(default, alias = "testsJson")]
    pub tests_json: Option<String>,
    #[serde(default)]
    pub provenance: Option<String>,
    #[serde(default, alias = "sourceEpisodeIds")]
    pub source_episode_ids: Option<Vec<String>>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// Validation result stored in `validation_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityValidation {
    pub ok: bool,
    #[serde(default)]
    pub errors: Vec<String>,
    pub checked_at_ms: i64,
    pub validator: String,
}

/// A historical version snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityVersion {
    pub id: String,
    pub capability_id: String,
    pub version: i64,
    pub source: String,
    pub schema_json: String,
    #[serde(default)]
    pub validation_json: Option<String>,
    pub created_at_ms: i64,
}

/// A recorded run row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityRun {
    pub id: String,
    pub capability_id: String,
    pub status: String,
    pub input_json: String,
    pub output_json: String,
    pub error: Option<String>,
    pub duration_ms: i64,
    pub created_at_ms: i64,
}

/// Full detail view of a capability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityDetail {
    #[serde(flatten)]
    pub capability: Capability,
    pub validation: Option<CapabilityValidation>,
    pub versions: Vec<CapabilityVersion>,
    pub runs: Vec<CapabilityRun>,
}

/// Result of `capability_run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityRunResult {
    pub id: String,
    pub capability_id: String,
    pub status: String,
    pub ok: bool,
    pub output: String,
    pub error: Option<String>,
    pub duration_ms: i64,
    pub created_at_ms: i64,
}

/// Internal execution outcome before it is persisted as a run row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityExecution {
    pub status: String,
    pub ok: bool,
    pub output: String,
    pub error: Option<String>,
    pub duration_ms: i64,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Create the additive capability tables if they do not exist.
pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_capabilities (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            schema_json TEXT NOT NULL DEFAULT '{}',
            source TEXT NOT NULL DEFAULT '',
            language TEXT NOT NULL DEFAULT '',
            entrypoint TEXT NOT NULL DEFAULT '',
            version INTEGER NOT NULL DEFAULT 1,
            status TEXT NOT NULL DEFAULT 'candidate',
            validation_json TEXT,
            tests_json TEXT,
            provenance TEXT NOT NULL DEFAULT '',
            source_episode_ids_json TEXT NOT NULL DEFAULT '[]',
            scope TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            UNIQUE(name, scope)
        );
        CREATE INDEX IF NOT EXISTS idx_haru_capabilities_scope
            ON haru_capabilities(scope);
        CREATE INDEX IF NOT EXISTS idx_haru_capabilities_kind_status
            ON haru_capabilities(kind, status);

        CREATE TABLE IF NOT EXISTS haru_capability_versions (
            id TEXT PRIMARY KEY,
            capability_id TEXT NOT NULL,
            version INTEGER NOT NULL,
            source TEXT NOT NULL DEFAULT '',
            schema_json TEXT NOT NULL DEFAULT '{}',
            validation_json TEXT,
            created_at_ms INTEGER NOT NULL,
            UNIQUE(capability_id, version)
        );
        CREATE INDEX IF NOT EXISTS idx_haru_capability_versions_capability
            ON haru_capability_versions(capability_id, version);

        CREATE TABLE IF NOT EXISTS haru_capability_runs (
            id TEXT PRIMARY KEY,
            capability_id TEXT NOT NULL,
            status TEXT NOT NULL,
            input_json TEXT NOT NULL DEFAULT 'null',
            output_json TEXT NOT NULL DEFAULT '',
            error TEXT,
            duration_ms INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_haru_capability_runs_capability_created
            ON haru_capability_runs(capability_id, created_at_ms DESC);",
    )
    .map_err(|e| format!("capability schema: {e}"))
}

fn map_capability(row: &Row<'_>) -> rusqlite::Result<Capability> {
    let episodes_json: String = row
        .get("source_episode_ids_json")
        .unwrap_or_else(|_| "[]".to_string());
    let source_episode_ids =
        serde_json::from_str::<Vec<String>>(&episodes_json).unwrap_or_default();
    Ok(Capability {
        id: row.get("id")?,
        name: row.get("name")?,
        kind: row.get("kind")?,
        description: row.get("description")?,
        schema_json: row.get("schema_json")?,
        source: row.get("source")?,
        language: row.get("language")?,
        entrypoint: row.get("entrypoint")?,
        version: row.get("version")?,
        status: row.get("status")?,
        validation_json: row.get("validation_json")?,
        tests_json: row.get("tests_json")?,
        provenance: row.get("provenance")?,
        source_episode_ids,
        scope: row.get("scope")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_version(row: &Row<'_>) -> rusqlite::Result<CapabilityVersion> {
    Ok(CapabilityVersion {
        id: row.get("id")?,
        capability_id: row.get("capability_id")?,
        version: row.get("version")?,
        source: row.get("source")?,
        schema_json: row.get("schema_json")?,
        validation_json: row.get("validation_json")?,
        created_at_ms: row.get("created_at_ms")?,
    })
}

fn map_run(row: &Row<'_>) -> rusqlite::Result<CapabilityRun> {
    Ok(CapabilityRun {
        id: row.get("id")?,
        capability_id: row.get("capability_id")?,
        status: row.get("status")?,
        input_json: row.get("input_json")?,
        output_json: row.get("output_json")?,
        error: row.get("error")?,
        duration_ms: row.get("duration_ms")?,
        created_at_ms: row.get("created_at_ms")?,
    })
}

fn find_capability(conn: &Connection, id: &str) -> Result<Option<Capability>, String> {
    let sql = format!("SELECT {CAP_COLS} FROM haru_capabilities WHERE id = ?1");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![id]).map_err(|e| e.to_string())?;
    match rows.next().map_err(|e| e.to_string())? {
        Some(row) => map_capability(row)
            .map(Some)
            .map_err(|e| format!("capability database error: {e}")),
        None => Ok(None),
    }
}

fn require_capability(conn: &Connection, id: &str) -> Result<Capability, String> {
    find_capability(conn, id)?.ok_or_else(|| format!("capability '{id}' not found"))
}

fn exists_by_name(
    conn: &Connection,
    name: &str,
    scope: &str,
    exclude_id: Option<&str>,
) -> Result<bool, String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM haru_capabilities WHERE name = ?1 AND scope = ?2 LIMIT 1",
            params![name, scope],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("capability database error: {e}"))?;
    Ok(match existing {
        Some(id) => exclude_id.map(|excluded| excluded != id).unwrap_or(true),
        None => false,
    })
}

fn max_version(conn: &Connection, capability_id: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM haru_capability_versions WHERE capability_id = ?1",
        params![capability_id],
        |row| row.get::<_, i64>(0),
    )
    .map_err(|e| format!("capability database error: {e}"))
}

fn normalize_scope(scope: Option<&str>) -> String {
    crate::agent::evo::store::normalize_scope(scope.unwrap_or("global"))
}

fn normalize_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("capability name must not be empty".to_string());
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(format!("capability name exceeds {MAX_NAME_BYTES} bytes"));
    }
    if name.contains("..") {
        return Err("capability name must not contain '..'".to_string());
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return Err("capability name must start with an ASCII letter or digit".to_string());
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(format!(
            "capability name '{name}' may only contain ASCII letters, digits, '_', '-' and '.'"
        ));
    }
    Ok(name.to_string())
}

fn normalize_kind(raw: &str) -> Result<String, String> {
    let kind = raw.trim().to_ascii_lowercase();
    if CAPABILITY_KINDS.contains(&kind.as_str()) {
        Ok(kind)
    } else {
        Err(format!(
            "invalid capability kind '{raw}'; expected one of: {}",
            CAPABILITY_KINDS.join(", ")
        ))
    }
}

fn is_code_kind(kind: &str) -> bool {
    kind == "script" || kind == "tool"
}

fn normalize_code_language(raw: &str) -> Result<String, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "javascript" | "js" | "node" | "mjs" | "cjs" => Ok("javascript".to_string()),
        "typescript" | "ts" => Ok("typescript".to_string()),
        _ => Err(format!(
            "unsupported capability language '{raw}' for script/tool; expected javascript or typescript"
        )),
    }
}

fn normalize_plain_language(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return Ok("text".to_string());
    }
    if lower.len() > 32
        || !lower
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'.'))
    {
        return Err(format!("invalid capability language '{raw}'"));
    }
    Ok(lower)
}

fn normalize_language(kind: &str, raw: &str) -> Result<String, String> {
    if is_code_kind(kind) {
        normalize_code_language(raw)
    } else {
        normalize_plain_language(raw)
    }
}

fn normalize_schema(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let text = if trimmed.is_empty() { "{}" } else { trimmed };
    if text.len() > MAX_SCHEMA_BYTES {
        return Err(format!("schema_json exceeds {MAX_SCHEMA_BYTES} bytes"));
    }
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("schema_json is not valid JSON: {e}"))?;
    match value {
        Value::Object(_) | Value::Bool(_) => Ok(text.to_string()),
        _ => Err("schema_json must be a JSON object or boolean".to_string()),
    }
}

fn normalize_description(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.len() > MAX_DESCRIPTION_BYTES {
        return Err(format!("description exceeds {MAX_DESCRIPTION_BYTES} bytes"));
    }
    reject_secret_in("description", text)?;
    Ok(text.to_string())
}

fn normalize_entrypoint(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.len() > MAX_ENTRYPOINT_BYTES {
        return Err(format!("entrypoint exceeds {MAX_ENTRYPOINT_BYTES} bytes"));
    }
    reject_secret_in("entrypoint", text)?;
    Ok(text.to_string())
}

fn normalize_provenance(raw: Option<&str>) -> Result<String, String> {
    let text = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("manual");
    if text.len() > MAX_PROVENANCE_BYTES {
        return Err(format!("provenance exceeds {MAX_PROVENANCE_BYTES} bytes"));
    }
    reject_secret_in("provenance", text)?;
    Ok(text.to_string())
}

fn normalize_tests_json(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if text.len() > MAX_TESTS_BYTES {
        return Err(format!("tests_json exceeds {MAX_TESTS_BYTES} bytes"));
    }
    reject_secret_in("tests_json", text)?;
    serde_json::from_str::<Value>(text)
        .map_err(|e| format!("tests_json is not valid JSON: {e}"))?;
    Ok(Some(text.to_string()))
}

fn normalize_source_episode_ids(ids: Vec<String>) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for raw in ids {
        let id = raw.trim();
        if id.is_empty() {
            continue;
        }
        if id.len() > MAX_EPISODE_ID_BYTES {
            return Err(format!(
                "source episode id exceeds {MAX_EPISODE_ID_BYTES} bytes"
            ));
        }
        reject_secret_in("source_episode_ids", id)?;
        if !out.iter().any(|existing| existing == id) {
            out.push(id.to_string());
        }
        if out.len() >= MAX_SOURCE_EPISODES {
            break;
        }
    }
    Ok(out)
}

// ── Secret literal detection / redaction ────────────────────────────────────

struct SecretPattern {
    prefix: &'static str,
    min_tail: usize,
    label: &'static str,
}

const SECRET_PATTERNS: &[SecretPattern] = &[
    SecretPattern {
        prefix: "AKIA",
        min_tail: 16,
        label: "AWS access key",
    },
    SecretPattern {
        prefix: "ASIA",
        min_tail: 16,
        label: "AWS access key",
    },
    SecretPattern {
        prefix: "sk-",
        min_tail: 16,
        label: "API secret key",
    },
    SecretPattern {
        prefix: "sk_live_",
        min_tail: 16,
        label: "Stripe secret key",
    },
    SecretPattern {
        prefix: "sk_test_",
        min_tail: 16,
        label: "Stripe secret key",
    },
    SecretPattern {
        prefix: "ghp_",
        min_tail: 16,
        label: "GitHub token",
    },
    SecretPattern {
        prefix: "gho_",
        min_tail: 16,
        label: "GitHub token",
    },
    SecretPattern {
        prefix: "ghu_",
        min_tail: 16,
        label: "GitHub token",
    },
    SecretPattern {
        prefix: "ghs_",
        min_tail: 16,
        label: "GitHub token",
    },
    SecretPattern {
        prefix: "ghr_",
        min_tail: 16,
        label: "GitHub token",
    },
    SecretPattern {
        prefix: "github_pat_",
        min_tail: 16,
        label: "GitHub token",
    },
    SecretPattern {
        prefix: "glpat-",
        min_tail: 16,
        label: "GitLab token",
    },
    SecretPattern {
        prefix: "xoxb-",
        min_tail: 10,
        label: "Slack token",
    },
    SecretPattern {
        prefix: "xoxp-",
        min_tail: 10,
        label: "Slack token",
    },
    SecretPattern {
        prefix: "xoxa-",
        min_tail: 10,
        label: "Slack token",
    },
    SecretPattern {
        prefix: "xoxr-",
        min_tail: 10,
        label: "Slack token",
    },
    SecretPattern {
        prefix: "xoxs-",
        min_tail: 10,
        label: "Slack token",
    },
    SecretPattern {
        prefix: "AIza",
        min_tail: 20,
        label: "Google API key",
    },
];

fn is_secret_token_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_secret_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

/// Collect byte spans of obvious credential-like literals. All patterns are
/// ASCII, so every returned span is a valid UTF-8 boundary.
fn collect_secret_spans(text: &str) -> Vec<(usize, usize, &'static str)> {
    let bytes = text.as_bytes();
    let mut spans: Vec<(usize, usize, &'static str)> = Vec::new();

    if let Some(begin) = text.find("-----BEGIN ") {
        if let Some(rel_header_end) = text[begin..].find("PRIVATE KEY-----") {
            let header_end = begin + rel_header_end + "PRIVATE KEY-----".len();
            let end = match text[header_end..].find("-----END") {
                Some(rel_end) => {
                    let end_start = header_end + rel_end;
                    match text[end_start..].find('\n') {
                        Some(rel_nl) => end_start + rel_nl,
                        None => text.len(),
                    }
                }
                None => text.len(),
            };
            spans.push((begin, end, "private key block"));
        }
    }

    for pattern in SECRET_PATTERNS {
        let mut from = 0usize;
        while let Some(rel) = text[from..].find(pattern.prefix) {
            let start = from + rel;
            let after = start + pattern.prefix.len();
            let boundary_ok = start == 0 || !is_secret_word_byte(bytes[start - 1]);
            if boundary_ok {
                let mut end = after;
                while end < bytes.len() && is_secret_token_char(bytes[end]) {
                    end += 1;
                }
                if end - after >= pattern.min_tail {
                    spans.push((start, end, pattern.label));
                }
            }
            from = after;
        }
    }

    spans.sort_by_key(|(start, _, _)| *start);
    spans
}

/// Return the label of the first obvious secret-like literal in `text`.
pub fn find_secret_literal(text: &str) -> Option<&'static str> {
    collect_secret_spans(text)
        .into_iter()
        .next()
        .map(|(_, _, label)| label)
}

fn reject_secret_in(field: &str, text: &str) -> Result<(), String> {
    if let Some(label) = find_secret_literal(text) {
        Err(format!(
            "secret-like literal detected in {field} ({label}); remove credentials before storing capabilities"
        ))
    } else {
        Ok(())
    }
}

/// Replace obvious credential-like literals with `[REDACTED]`.
pub fn redact_secrets(text: &str) -> String {
    let spans = collect_secret_spans(text);
    if spans.is_empty() {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end, _) in spans {
        if start < cursor || end > text.len() {
            continue;
        }
        output.push_str(&text[cursor..start]);
        output.push_str("[REDACTED]");
        cursor = end;
    }
    output.push_str(&text[cursor..]);
    output
}

fn redact_json_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            let redacted = redact_secrets(text);
            *text = redacted;
        }
        Value::Array(items) => {
            for item in items {
                redact_json_value(item);
            }
        }
        Value::Object(map) => {
            for (_, item) in map.iter_mut() {
                redact_json_value(item);
            }
        }
        _ => {}
    }
}

fn bound_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    const MARKER: &str = "\n[truncated]";
    let budget = max_bytes.saturating_sub(MARKER.len());
    let mut cut = budget.min(text.len());
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut output = String::with_capacity(cut + MARKER.len());
    output.push_str(&text[..cut]);
    output.push_str(MARKER);
    output
}

// ── Validation ──────────────────────────────────────────────────────────────

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(label: &str) -> Result<Self, String> {
        let base = std::env::temp_dir().join("haru-capabilities");
        std::fs::create_dir_all(&base)
            .map_err(|e| format!("failed to create capability temp directory: {e}"))?;
        let path = base.join(format!("{label}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path)
            .map_err(|e| format!("failed to create capability temp directory: {e}"))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct NodeCommandOutput {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn resolve_node_runtime() -> Option<crate::lsp::managed::node::NodeRuntime> {
    if let Ok(explicit) = std::env::var("HARU_CODE_MODE_NODE") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            let version = crate::lsp::managed::node::run_version_probe(&path)
                .unwrap_or_else(|| "unknown".to_string());
            return Some(crate::lsp::managed::node::NodeRuntime {
                version,
                executable: path,
                sha256: String::new(),
                managed: false,
            });
        }
    }
    if let Some(runtime) = crate::lsp::managed::node::installed() {
        return Some(runtime);
    }
    if let Some(runtime) = crate::lsp::managed::node::system_runtime() {
        return Some(runtime);
    }
    crate::lsp::managed::node::which("node").map(|path| {
        let executable = PathBuf::from(path);
        let version = crate::lsp::managed::node::run_version_probe(&executable)
            .unwrap_or_else(|| "unknown".to_string());
        crate::lsp::managed::node::NodeRuntime {
            version,
            executable,
            sha256: String::new(),
            managed: false,
        }
    })
}

/// The only parent environment a validation child may see. Mirrors Code Mode:
/// provider keys, session tokens, NODE_OPTIONS and proxy credentials are
/// dropped before Node starts.
const PRESERVED_ENV_VARS: &[&str] = &[
    "PATH",
    "SystemRoot",
    "WINDIR",
    "SystemDrive",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PATHEXT",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
];

fn apply_isolated_env(command: &mut std::process::Command) {
    command.env_clear();
    for key in PRESERVED_ENV_VARS {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
}

fn read_pipe_bounded<R: Read + Send + 'static>(
    pipe: Option<R>,
    limit: usize,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = pipe {
            let _ = pipe.take(limit as u64).read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

fn run_node_command(
    runtime: &crate::lsp::managed::node::NodeRuntime,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Result<NodeCommandOutput, String> {
    let mut command = crate::proc::hidden_cmd(&runtime.program());
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_isolated_env(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("failed to start Node for syntax check: {e}"))?;
    let stdout_handle = read_pipe_bounded(child.stdout.take(), 64 * 1024);
    let stderr_handle = read_pipe_bounded(child.stderr.take(), 64 * 1024);
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() > timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed to wait for Node syntax check: {e}"));
            }
        }
    };
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(NodeCommandOutput {
        success: status.map(|s| s.success()).unwrap_or(false),
        code: status.and_then(|s| s.code()),
        stdout,
        stderr,
        timed_out,
    })
}

fn format_node_error(prefix: &str, output: &NodeCommandOutput) -> String {
    let detail = if !output.stderr.trim().is_empty() {
        output.stderr.trim()
    } else if !output.stdout.trim().is_empty() {
        output.stdout.trim()
    } else {
        ""
    };
    let bounded = bound_text(detail, 3000);
    if bounded.is_empty() {
        format!(
            "{prefix} (exit code {})",
            output
                .code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "unknown".to_string())
        )
    } else {
        format!("{prefix}: {bounded}")
    }
}

fn semver_major_minor(version: &str) -> Option<(u32, u32)> {
    let core = version.trim().trim_start_matches('v');
    let mut parts = core.split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    Some((major, minor))
}

fn supports_typescript(version: &str) -> bool {
    match semver_major_minor(version) {
        Some((major, minor)) => major > 22 || (major == 22 && minor >= 6),
        None => true,
    }
}

fn supports_typescript_strip(version: &str) -> bool {
    match semver_major_minor(version) {
        Some((22, minor)) => minor >= 13,
        Some((23, minor)) => minor >= 2,
        Some((major, _)) => major > 23,
        None => true,
    }
}

enum SyntaxCheck {
    Ok,
    SyntaxError(String),
}

fn check_js_syntax(language: &str, source: &str) -> Result<SyntaxCheck, String> {
    let runtime = resolve_node_runtime().ok_or_else(|| {
        "Node runtime unavailable: install Node.js or set HARU_CODE_MODE_NODE to enable JavaScript/TypeScript validation".to_string()
    })?;
    let dir = TempDirGuard::create("check")?;
    let timeout = Duration::from_secs(10);

    if language == "typescript" {
        if !supports_typescript(&runtime.version) {
            return Err(format!(
                "TypeScript capability support requires Node 22.6+ (found {})",
                runtime.version
            ));
        }
        if !supports_typescript_strip(&runtime.version) {
            return Err(format!(
                "TypeScript syntax validation requires Node 22.13+ (found {})",
                runtime.version
            ));
        }
        let ts_path = dir.path().join("script.ts");
        let js_path = dir.path().join("stripped.mjs");
        std::fs::write(&ts_path, source)
            .map_err(|e| format!("failed to write temp script for validation: {e}"))?;
        const STRIP_HELPER: &str = "import { stripTypeScriptTypes } from 'node:module'; import fs from 'node:fs'; const [src, out] = process.argv.slice(1); fs.writeFileSync(out, stripTypeScriptTypes(fs.readFileSync(src, 'utf8')));";
        let args = vec![
            "--no-warnings".to_string(),
            "--input-type=module".to_string(),
            "-e".to_string(),
            STRIP_HELPER.to_string(),
            ts_path.to_string_lossy().into_owned(),
            js_path.to_string_lossy().into_owned(),
        ];
        let stripped = run_node_command(&runtime, &args, dir.path(), timeout)?;
        if stripped.timed_out {
            return Ok(SyntaxCheck::SyntaxError(
                "typescript syntax check timed out".to_string(),
            ));
        }
        if !stripped.success {
            return Ok(SyntaxCheck::SyntaxError(format_node_error(
                "typescript syntax check failed",
                &stripped,
            )));
        }
        let args = vec![
            "--max-old-space-size=128".to_string(),
            "--check".to_string(),
            js_path.to_string_lossy().into_owned(),
        ];
        let checked = run_node_command(&runtime, &args, dir.path(), timeout)?;
        if checked.timed_out {
            return Ok(SyntaxCheck::SyntaxError(
                "typescript syntax check timed out".to_string(),
            ));
        }
        if !checked.success {
            return Ok(SyntaxCheck::SyntaxError(format_node_error(
                "typescript syntax check failed",
                &checked,
            )));
        }
        Ok(SyntaxCheck::Ok)
    } else {
        let js_path = dir.path().join("script.mjs");
        std::fs::write(&js_path, source)
            .map_err(|e| format!("failed to write temp script for validation: {e}"))?;
        let args = vec![
            "--max-old-space-size=128".to_string(),
            "--check".to_string(),
            js_path.to_string_lossy().into_owned(),
        ];
        let checked = run_node_command(&runtime, &args, dir.path(), timeout)?;
        if checked.timed_out {
            return Ok(SyntaxCheck::SyntaxError(
                "javascript syntax check timed out".to_string(),
            ));
        }
        if !checked.success {
            return Ok(SyntaxCheck::SyntaxError(format_node_error(
                "javascript syntax check failed",
                &checked,
            )));
        }
        Ok(SyntaxCheck::Ok)
    }
}

fn schema_has_content(schema_text: &str) -> bool {
    match serde_json::from_str::<Value>(schema_text) {
        Ok(Value::Object(map)) => !map.is_empty(),
        Ok(Value::Bool(true)) => true,
        _ => false,
    }
}

fn validate_capability_content(
    kind_raw: &str,
    language_raw: &str,
    source: &str,
    schema_json: &str,
    description: Option<&str>,
) -> Result<CapabilityValidation, String> {
    let mut errors: Vec<String> = Vec::new();
    let kind = kind_raw.trim().to_ascii_lowercase();
    if !CAPABILITY_KINDS.contains(&kind.as_str()) {
        errors.push(format!(
            "invalid capability kind '{kind_raw}'; expected one of: {}",
            CAPABILITY_KINDS.join(", ")
        ));
    }

    if source.len() > MAX_SOURCE_BYTES {
        errors.push(format!(
            "source exceeds {MAX_SOURCE_BYTES} bytes ({} bytes)",
            source.len()
        ));
    }

    let trimmed_schema = schema_json.trim();
    let schema_text = if trimmed_schema.is_empty() {
        "{}"
    } else {
        trimmed_schema
    };
    if schema_text.len() > MAX_SCHEMA_BYTES {
        errors.push(format!("schema_json exceeds {MAX_SCHEMA_BYTES} bytes"));
    } else {
        match serde_json::from_str::<Value>(schema_text) {
            Ok(Value::Object(_)) | Ok(Value::Bool(_)) => {}
            Ok(_) => errors.push("schema_json must be a JSON object or boolean".to_string()),
            Err(e) => errors.push(format!("schema_json is not valid JSON: {e}")),
        }
    }

    if let Some(label) = find_secret_literal(source) {
        errors.push(format!(
            "secret-like literal detected in source ({label}); remove credentials"
        ));
    }
    if let Some(label) = find_secret_literal(schema_text) {
        errors.push(format!(
            "secret-like literal detected in schema_json ({label}); remove credentials"
        ));
    }
    if let Some(description) = description {
        if let Some(label) = find_secret_literal(description) {
            errors.push(format!(
                "secret-like literal detected in description ({label}); remove credentials"
            ));
        }
    }

    let is_code = is_code_kind(&kind);
    if is_code {
        match normalize_code_language(language_raw) {
            Err(e) => errors.push(e),
            Ok(language) => {
                if source.trim().is_empty() {
                    errors.push("source must not be empty".to_string());
                }
                if errors.is_empty() {
                    match check_js_syntax(&language, source)? {
                        SyntaxCheck::Ok => {}
                        SyntaxCheck::SyntaxError(message) => errors.push(message),
                    }
                }
            }
        }
    } else {
        if let Err(e) = normalize_plain_language(language_raw) {
            errors.push(e);
        }
        let has_source = !source.trim().is_empty();
        let has_schema = schema_has_content(schema_text);
        let has_description = description
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        if !(has_source || has_schema || has_description) {
            errors.push("capability has no source, schema, or description content".to_string());
        }
    }

    let validator = if is_code {
        "schema+node-check"
    } else {
        "schema+content"
    };
    Ok(CapabilityValidation {
        ok: errors.is_empty(),
        errors,
        checked_at_ms: now_ms(),
        validator: validator.to_string(),
    })
}

/// Validate a capability source/schema without touching the database.
///
/// For `script`/`tool` JavaScript or TypeScript sources this runs a Node
/// syntax check on a temporary file; if Node is unavailable it returns an
/// honest `Err`. Other validation failures are returned as
/// `CapabilityValidation { ok: false, errors: [...] }`.
pub fn capability_validate_source(
    kind: &str,
    language: &str,
    source: &str,
    schema_json: &str,
) -> Result<CapabilityValidation, String> {
    validate_capability_content(kind, language, source, schema_json, None)
}

fn parse_validation(validation_json: Option<&str>) -> Option<CapabilityValidation> {
    serde_json::from_str::<CapabilityValidation>(validation_json?).ok()
}

fn stored_validation_ok(cap: &Capability) -> bool {
    parse_validation(cap.validation_json.as_deref())
        .map(|validation| validation.ok)
        .unwrap_or(false)
}

// ── CRUD / lifecycle (connection-scoped API, also used by tests) ────────────

/// List capabilities with optional scope/kind/status filters.
pub fn list_capabilities(
    conn: &Connection,
    scope: Option<&str>,
    kind: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<Capability>, String> {
    ensure_schema(conn)?;
    let scope_filter = scope.map(|value| normalize_scope(Some(value)));
    let kind_filter = kind.map(|value| value.trim().to_ascii_lowercase());
    let status_filter = status.map(|value| value.trim().to_ascii_lowercase());
    let sql = format!(
        "SELECT {CAP_COLS} FROM haru_capabilities
         WHERE (?1 IS NULL OR scope = ?1)
           AND (?2 IS NULL OR kind = ?2)
           AND (?3 IS NULL OR status = ?3)
         ORDER BY updated_at_ms DESC, rowid DESC
         LIMIT 500"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            params![scope_filter, kind_filter, status_filter],
            map_capability,
        )
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("capability database error: {e}"))?);
    }
    Ok(out)
}

fn versions_for(conn: &Connection, capability_id: &str) -> Result<Vec<CapabilityVersion>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, capability_id, version, source, schema_json, validation_json, created_at_ms
             FROM haru_capability_versions
             WHERE capability_id = ?1
             ORDER BY version ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![capability_id], map_version)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("capability database error: {e}"))?);
    }
    Ok(out)
}

fn recent_runs_for(
    conn: &Connection,
    capability_id: &str,
    limit: i64,
) -> Result<Vec<CapabilityRun>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, capability_id, status, input_json, output_json, error, duration_ms, created_at_ms
             FROM haru_capability_runs
             WHERE capability_id = ?1
             ORDER BY created_at_ms DESC, rowid DESC
             LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![capability_id, limit], map_run)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("capability database error: {e}"))?);
    }
    Ok(out)
}

/// Return a capability with validation, version history and recent runs.
pub fn get_capability(conn: &Connection, id: &str) -> Result<CapabilityDetail, String> {
    ensure_schema(conn)?;
    let capability = require_capability(conn, id)?;
    let validation = parse_validation(capability.validation_json.as_deref());
    let versions = versions_for(conn, &capability.id)?;
    let runs = recent_runs_for(conn, &capability.id, 20)?;
    Ok(CapabilityDetail {
        capability,
        validation,
        versions,
        runs,
    })
}

/// Create a new capability candidate. Rejects unsafe names, oversized
/// sources, invalid schemas and secret-like literals.
pub fn create_capability(
    conn: &Connection,
    input: CapabilityCreateInput,
) -> Result<Capability, String> {
    ensure_schema(conn)?;
    let now = now_ms();
    let name = normalize_name(&input.name)?;
    let kind = normalize_kind(&input.kind)?;
    let language = normalize_language(&kind, &input.language)?;
    let description = normalize_description(&input.description)?;
    let schema_json = normalize_schema(&input.schema_json)?;
    if input.source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "source exceeds {MAX_SOURCE_BYTES} bytes ({} bytes)",
            input.source.len()
        ));
    }
    let source = input.source;
    reject_secret_in("source", &source)?;
    reject_secret_in("schema_json", &schema_json)?;
    let entrypoint = normalize_entrypoint(&input.entrypoint)?;
    let tests_json = normalize_tests_json(input.tests_json.as_deref())?;
    let provenance = normalize_provenance(Some(&input.provenance))?;
    let source_episode_ids = normalize_source_episode_ids(input.source_episode_ids)?;
    let scope = normalize_scope(input.scope.as_deref());

    if exists_by_name(conn, &name, &scope, None)? {
        return Err(format!(
            "capability '{name}' already exists in scope '{scope}'"
        ));
    }

    let source_episode_ids_json = serde_json::to_string(&source_episode_ids)
        .map_err(|e| format!("failed to serialize source episode ids: {e}"))?;
    let id = format!("cap_{}", Uuid::new_v4().simple());
    let version_id = format!("capver_{}", Uuid::new_v4().simple());
    let version = 1i64;

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO haru_capabilities
            (id, name, kind, description, schema_json, source, language, entrypoint, version, status,
             validation_json, tests_json, provenance, source_episode_ids_json, scope,
             created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'candidate', NULL, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            &id,
            &name,
            &kind,
            &description,
            &schema_json,
            &source,
            &language,
            &entrypoint,
            version,
            &tests_json,
            &provenance,
            &source_episode_ids_json,
            &scope,
            now
        ],
    )
    .map_err(map_sqlite_error)?;
    tx.execute(
        "INSERT INTO haru_capability_versions
            (id, capability_id, version, source, schema_json, validation_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
        params![&version_id, &id, version, &source, &schema_json, now],
    )
    .map_err(map_sqlite_error)?;
    tx.commit().map_err(|e| e.to_string())?;
    require_capability(conn, &id)
}

fn map_sqlite_error(error: rusqlite::Error) -> String {
    let text = error.to_string();
    if text.contains("UNIQUE constraint failed") {
        "a capability with that name already exists in this scope".to_string()
    } else {
        format!("capability database error: {text}")
    }
}

/// Apply a sparse patch. Changing source, schema, kind or language bumps the
/// version, resets the status to candidate and clears validation.
pub fn update_capability(
    conn: &Connection,
    id: &str,
    patch: CapabilityPatch,
) -> Result<Capability, String> {
    ensure_schema(conn)?;
    let existing = require_capability(conn, id)?;
    let now = now_ms();

    let name = match patch.name {
        Some(value) => normalize_name(&value)?,
        None => existing.name.clone(),
    };
    let kind = match patch.kind {
        Some(value) => normalize_kind(&value)?,
        None => existing.kind.clone(),
    };
    let language = match patch.language {
        Some(value) => normalize_language(&kind, &value)?,
        None => {
            if kind != existing.kind {
                normalize_language(&kind, &existing.language)?
            } else {
                existing.language.clone()
            }
        }
    };
    let description = match patch.description {
        Some(value) => normalize_description(&value)?,
        None => existing.description.clone(),
    };
    let schema_json = match patch.schema_json {
        Some(value) => normalize_schema(&value)?,
        None => existing.schema_json.clone(),
    };
    let source = match patch.source {
        Some(value) => {
            if value.len() > MAX_SOURCE_BYTES {
                return Err(format!(
                    "source exceeds {MAX_SOURCE_BYTES} bytes ({} bytes)",
                    value.len()
                ));
            }
            value
        }
        None => existing.source.clone(),
    };
    let entrypoint = match patch.entrypoint {
        Some(value) => normalize_entrypoint(&value)?,
        None => existing.entrypoint.clone(),
    };
    let tests_json = match patch.tests_json {
        Some(value) => normalize_tests_json(Some(&value))?,
        None => existing.tests_json.clone(),
    };
    let provenance = match patch.provenance {
        Some(value) => normalize_provenance(Some(&value))?,
        None => existing.provenance.clone(),
    };
    let source_episode_ids = match patch.source_episode_ids {
        Some(value) => normalize_source_episode_ids(value)?,
        None => existing.source_episode_ids.clone(),
    };
    let scope = match patch.scope {
        Some(value) => normalize_scope(Some(&value)),
        None => existing.scope.clone(),
    };

    reject_secret_in("source", &source)?;
    reject_secret_in("schema_json", &schema_json)?;

    if (name != existing.name || scope != existing.scope)
        && exists_by_name(conn, &name, &scope, Some(&existing.id))?
    {
        return Err(format!(
            "capability '{name}' already exists in scope '{scope}'"
        ));
    }

    let content_changed = source != existing.source
        || schema_json != existing.schema_json
        || kind != existing.kind
        || language != existing.language;

    let (new_version, new_status, new_validation_json) = if content_changed {
        let next = existing.version.max(max_version(conn, &existing.id)?) + 1;
        (next, "candidate".to_string(), None)
    } else {
        (
            existing.version,
            existing.status.clone(),
            existing.validation_json.clone(),
        )
    };
    let source_episode_ids_json = serde_json::to_string(&source_episode_ids)
        .map_err(|e| format!("failed to serialize source episode ids: {e}"))?;

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE haru_capabilities SET
            name = ?1, kind = ?2, description = ?3, schema_json = ?4, source = ?5,
            language = ?6, entrypoint = ?7, version = ?8, status = ?9, validation_json = ?10,
            tests_json = ?11, provenance = ?12, source_episode_ids_json = ?13, scope = ?14,
            updated_at_ms = ?15
         WHERE id = ?16",
        params![
            &name,
            &kind,
            &description,
            &schema_json,
            &source,
            &language,
            &entrypoint,
            new_version,
            &new_status,
            &new_validation_json,
            &tests_json,
            &provenance,
            &source_episode_ids_json,
            &scope,
            now,
            &existing.id
        ],
    )
    .map_err(map_sqlite_error)?;
    if content_changed {
        let version_id = format!("capver_{}", Uuid::new_v4().simple());
        tx.execute(
            "INSERT INTO haru_capability_versions
                (id, capability_id, version, source, schema_json, validation_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
            params![
                &version_id,
                &existing.id,
                new_version,
                &source,
                &schema_json,
                now
            ],
        )
        .map_err(map_sqlite_error)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    require_capability(conn, &existing.id)
}

/// Validate a stored capability and persist the validation result.
pub fn validate_capability(conn: &Connection, id: &str) -> Result<CapabilityValidation, String> {
    ensure_schema(conn)?;
    let cap = require_capability(conn, id)?;
    let validation = validate_capability_content(
        &cap.kind,
        &cap.language,
        &cap.source,
        &cap.schema_json,
        Some(&cap.description),
    )?;
    let validation_json = serde_json::to_string(&validation)
        .map_err(|e| format!("failed to serialize validation: {e}"))?;
    let now = now_ms();
    let next_status = match cap.status.as_str() {
        "promoted" => "promoted",
        "disabled" => "disabled",
        "rejected" => "rejected",
        _ => {
            if validation.ok {
                "validated"
            } else {
                "candidate"
            }
        }
    };
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE haru_capabilities
         SET validation_json = ?1, status = ?2, updated_at_ms = ?3
         WHERE id = ?4",
        params![&validation_json, next_status, now, &cap.id],
    )
    .map_err(map_sqlite_error)?;
    tx.execute(
        "UPDATE haru_capability_versions
         SET validation_json = ?1
         WHERE capability_id = ?2 AND version = ?3",
        params![&validation_json, &cap.id, cap.version],
    )
    .map_err(map_sqlite_error)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(validation)
}

/// Promote a validated capability, bumping its version and recording history.
pub fn promote_capability(conn: &Connection, id: &str) -> Result<Capability, String> {
    ensure_schema(conn)?;
    let cap = require_capability(conn, id)?;
    if cap.status != "validated" {
        return Err(format!(
            "capability must be validated before promotion (current status: {})",
            cap.status
        ));
    }
    if !stored_validation_ok(&cap) {
        return Err(
            "capability has no passing validation; run capability_validate before promotion"
                .to_string(),
        );
    }
    let now = now_ms();
    let new_version = cap.version.max(max_version(conn, &cap.id)?) + 1;
    let version_id = format!("capver_{}", Uuid::new_v4().simple());
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE haru_capabilities
         SET status = 'promoted', version = ?1, updated_at_ms = ?2
         WHERE id = ?3",
        params![new_version, now, &cap.id],
    )
    .map_err(map_sqlite_error)?;
    tx.execute(
        "INSERT INTO haru_capability_versions
            (id, capability_id, version, source, schema_json, validation_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            &version_id,
            &cap.id,
            new_version,
            &cap.source,
            &cap.schema_json,
            cap.validation_json.as_deref(),
            now
        ],
    )
    .map_err(map_sqlite_error)?;
    tx.commit().map_err(|e| e.to_string())?;
    require_capability(conn, &cap.id)
}

/// Change lifecycle status (candidate/validated/disabled/rejected). Promotion
/// must go through [`promote_capability`].
pub fn set_capability_status(
    conn: &Connection,
    id: &str,
    status: &str,
) -> Result<Capability, String> {
    ensure_schema(conn)?;
    let status = status.trim().to_ascii_lowercase();
    if !CAPABILITY_STATUSES.contains(&status.as_str()) {
        return Err(format!(
            "invalid capability status '{status}'; expected one of: {}",
            CAPABILITY_STATUSES.join(", ")
        ));
    }
    if status == "promoted" {
        return Err("use capability_promote to promote a validated capability".to_string());
    }
    let cap = require_capability(conn, id)?;
    if cap.status == status {
        return Ok(cap);
    }
    if status == "validated" && !stored_validation_ok(&cap) {
        return Err("capability must pass validation before status can be validated".to_string());
    }
    let now = now_ms();
    conn.execute(
        "UPDATE haru_capabilities SET status = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![&status, now, &cap.id],
    )
    .map_err(map_sqlite_error)?;
    require_capability(conn, &cap.id)
}

/// Return all recorded versions of a capability, oldest first.
pub fn list_capability_versions(
    conn: &Connection,
    id: &str,
) -> Result<Vec<CapabilityVersion>, String> {
    ensure_schema(conn)?;
    let cap = require_capability(conn, id)?;
    versions_for(conn, &cap.id)
}

/// Restore source/schema from a previous version as a fresh candidate version.
pub fn rollback_capability(
    conn: &Connection,
    id: &str,
    version: i64,
) -> Result<Capability, String> {
    ensure_schema(conn)?;
    let cap = require_capability(conn, id)?;
    let target: Option<CapabilityVersion> = conn
        .query_row(
            "SELECT id, capability_id, version, source, schema_json, validation_json, created_at_ms
             FROM haru_capability_versions
             WHERE capability_id = ?1 AND version = ?2",
            params![&cap.id, version],
            map_version,
        )
        .optional()
        .map_err(|e| format!("capability database error: {e}"))?;
    let Some(target) = target else {
        return Err(format!("capability '{}' has no version {version}", cap.id));
    };
    if target.version == cap.version
        && target.source == cap.source
        && target.schema_json == cap.schema_json
    {
        return Ok(cap);
    }
    let now = now_ms();
    let new_version = cap.version.max(max_version(conn, &cap.id)?) + 1;
    let version_id = format!("capver_{}", Uuid::new_v4().simple());
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE haru_capabilities SET
            source = ?1, schema_json = ?2, validation_json = ?3, version = ?4,
            status = 'candidate', updated_at_ms = ?5
         WHERE id = ?6",
        params![
            &target.source,
            &target.schema_json,
            target.validation_json.as_deref(),
            new_version,
            now,
            &cap.id
        ],
    )
    .map_err(map_sqlite_error)?;
    tx.execute(
        "INSERT INTO haru_capability_versions
            (id, capability_id, version, source, schema_json, validation_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            &version_id,
            &cap.id,
            new_version,
            &target.source,
            &target.schema_json,
            target.validation_json.as_deref(),
            now
        ],
    )
    .map_err(map_sqlite_error)?;
    tx.commit().map_err(|e| e.to_string())?;
    require_capability(conn, &cap.id)
}

/// Export a sanitized JSON bundle. Run history is excluded and legacy secret
/// literals are redacted.
pub fn export_capability(conn: &Connection, id: &str) -> Result<String, String> {
    ensure_schema(conn)?;
    let cap = require_capability(conn, id)?;
    let mut validation_value = cap
        .validation_json
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    if let Some(value) = validation_value.as_mut() {
        redact_json_value(value);
    }
    let episodes: Vec<String> = cap
        .source_episode_ids
        .iter()
        .map(|episode_id| redact_secrets(episode_id))
        .collect();
    let bundle = serde_json::json!({
        "format": "haru.capability.v1",
        "exported_at_ms": now_ms(),
        "id": cap.id,
        "name": cap.name,
        "kind": cap.kind,
        "description": redact_secrets(&cap.description),
        "schema_json": redact_secrets(&cap.schema_json),
        "source": redact_secrets(&cap.source),
        "language": cap.language,
        "entrypoint": cap.entrypoint,
        "version": cap.version,
        "status": cap.status,
        "tests_json": cap.tests_json.as_deref().map(redact_secrets),
        "provenance": redact_secrets(&cap.provenance),
        "source_episode_ids": episodes,
        "scope": cap.scope,
        "validation": validation_value,
    });
    serde_json::to_string_pretty(&bundle)
        .map_err(|e| format!("failed to serialize capability export: {e}"))
}

/// Delete a capability and its versions/runs. Returns false when missing.
pub fn delete_capability(conn: &Connection, id: &str) -> Result<bool, String> {
    ensure_schema(conn)?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM haru_capability_runs WHERE capability_id = ?1",
        params![id],
    )
    .map_err(map_sqlite_error)?;
    tx.execute(
        "DELETE FROM haru_capability_versions WHERE capability_id = ?1",
        params![id],
    )
    .map_err(map_sqlite_error)?;
    let deleted = tx
        .execute("DELETE FROM haru_capabilities WHERE id = ?1", params![id])
        .map_err(map_sqlite_error)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(deleted > 0)
}

// ── Execution ───────────────────────────────────────────────────────────────

fn inject_capability_input(source: &str, input_json: &str) -> String {
    let prefix = format!("globalThis.__HARU_CAPABILITY_INPUT__ = {input_json};\n");
    if let Some(rest) = source.strip_prefix("#!") {
        if let Some(newline) = rest.find('\n') {
            let mut out = String::with_capacity(source.len() + prefix.len());
            out.push_str("#!");
            out.push_str(&rest[..newline]);
            out.push('\n');
            out.push_str(&prefix);
            out.push_str(&rest[newline + 1..]);
            return out;
        }
    }
    format!("{prefix}{source}")
}

fn execution_failure(started: Instant, status: &str, error: String) -> CapabilityExecution {
    CapabilityExecution {
        status: status.to_string(),
        ok: false,
        output: String::new(),
        error: Some(error),
        duration_ms: started.elapsed().as_millis() as i64,
    }
}

/// Execute a promoted script/tool capability through the Code Mode sandbox.
/// Never uses `eval`; unsupported kinds/languages return a structured error.
pub async fn execute_capability(
    cap: &Capability,
    _input_value: &Value,
    input_json: &str,
) -> CapabilityExecution {
    let started = Instant::now();

    if !is_code_kind(&cap.kind) {
        return execution_failure(
            started,
            "unsupported",
            format!(
                "runtime execution unavailable: kind '{}' has no executable runtime",
                cap.kind
            ),
        );
    }
    let language = match normalize_code_language(&cap.language) {
        Ok(language) => language,
        Err(error) => {
            return execution_failure(
                started,
                "unsupported",
                format!("runtime execution unavailable: {error}"),
            )
        }
    };
    if cap.status != "promoted" {
        return execution_failure(
            started,
            "error",
            format!(
                "capability is not promoted (status: {}); validate and promote it before running",
                cap.status
            ),
        );
    }
    if input_json.len() > MAX_RUN_INPUT_BYTES {
        return execution_failure(
            started,
            "error",
            format!("input exceeds {MAX_RUN_INPUT_BYTES} bytes"),
        );
    }
    if cap.source.len() > MAX_SOURCE_BYTES {
        return execution_failure(
            started,
            "error",
            format!("capability source exceeds {MAX_SOURCE_BYTES} bytes"),
        );
    }
    if cap.source.trim().is_empty() {
        return execution_failure(started, "error", "capability source is empty".to_string());
    }
    if let Some(label) =
        find_secret_literal(&cap.source).or_else(|| find_secret_literal(&cap.schema_json))
    {
        return execution_failure(
            started,
            "error",
            format!("secret-like literal detected in capability ({label}); refusing to run"),
        );
    }

    let cwd = match TempDirGuard::create("run") {
        Ok(dir) => dir,
        Err(error) => {
            return execution_failure(
                started,
                "error",
                format!("failed to prepare capability runtime: {error}"),
            )
        }
    };
    let script = inject_capability_input(&cap.source, input_json);
    let request = crate::agent_tools::code_mode::CodeModeRequest::new(
        language,
        script,
        cwd.path().to_string_lossy().into_owned(),
    )
    .with_timeout(CAPABILITY_RUN_TIMEOUT_SECS);

    let result = crate::agent_tools::code_mode::run(request, |_tool, _args| async {
        Err::<Value, String>("capability scripts have no host tool access".to_string())
    })
    .await;
    drop(cwd);

    match result {
        Ok(run) => {
            let output = bound_text(&run.output, MAX_RUN_OUTPUT_BYTES);
            let ok = run.error.is_none();
            let status = if ok { "ok" } else { "error" };
            let error = run
                .error
                .map(|message| bound_text(&message, MAX_RUN_ERROR_BYTES));
            CapabilityExecution {
                status: status.to_string(),
                ok,
                output,
                error,
                duration_ms: started.elapsed().as_millis() as i64,
            }
        }
        Err(error) => {
            use crate::agent_tools::code_mode::CodeModeErrorCode;
            let code = error.code();
            let (status, message) = match code {
                CodeModeErrorCode::NodeUnavailable
                | CodeModeErrorCode::TypeScriptUnsupported
                | CodeModeErrorCode::UnsupportedLanguage => (
                    "unsupported",
                    format!("runtime execution unavailable: {error}"),
                ),
                _ => ("error", format!("capability run failed: {error}")),
            };
            execution_failure(started, status, message)
        }
    }
}

/// Persist a run row, bounding input/output/error and pruning old runs.
pub fn record_capability_run(
    conn: &Connection,
    capability_id: &str,
    input_json: &str,
    execution: &CapabilityExecution,
) -> Result<CapabilityRunResult, String> {
    ensure_schema(conn)?;
    let now = now_ms();
    let id = format!("caprun_{}", Uuid::new_v4().simple());
    let input_bounded = bound_text(input_json, MAX_RUN_INPUT_BYTES);
    let output_bounded = bound_text(&execution.output, MAX_RUN_OUTPUT_BYTES);
    let error_bounded = execution
        .error
        .as_deref()
        .map(|error| bound_text(error, MAX_RUN_ERROR_BYTES));
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO haru_capability_runs
            (id, capability_id, status, input_json, output_json, error, duration_ms, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            &id,
            capability_id,
            &execution.status,
            &input_bounded,
            &output_bounded,
            &error_bounded,
            execution.duration_ms,
            now
        ],
    )
    .map_err(map_sqlite_error)?;
    tx.execute(
        "DELETE FROM haru_capability_runs
         WHERE capability_id = ?1
           AND id NOT IN (
               SELECT id FROM haru_capability_runs
               WHERE capability_id = ?1
               ORDER BY created_at_ms DESC, rowid DESC
               LIMIT ?2
           )",
        params![capability_id, MAX_RUNS_PER_CAPABILITY],
    )
    .map_err(map_sqlite_error)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(CapabilityRunResult {
        id,
        capability_id: capability_id.to_string(),
        status: execution.status.clone(),
        ok: execution.ok,
        output: output_bounded,
        error: error_bounded,
        duration_ms: execution.duration_ms,
        created_at_ms: now,
    })
}

// ── Tauri commands ──────────────────────────────────────────────────────────

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

#[tauri::command]
pub fn capability_list(
    app_handle: AppHandle,
    scope: Option<String>,
    kind: Option<String>,
    status: Option<String>,
) -> Result<Vec<Capability>, String> {
    let conn = db_conn(&app_handle)?;
    list_capabilities(&conn, scope.as_deref(), kind.as_deref(), status.as_deref())
}

#[tauri::command]
pub fn capability_get(app_handle: AppHandle, id: String) -> Result<CapabilityDetail, String> {
    let conn = db_conn(&app_handle)?;
    get_capability(&conn, &id)
}

#[tauri::command]
pub fn capability_create(
    app_handle: AppHandle,
    input: CapabilityCreateInput,
) -> Result<Capability, String> {
    let conn = db_conn(&app_handle)?;
    create_capability(&conn, input)
}

#[tauri::command]
pub fn capability_update(
    app_handle: AppHandle,
    id: String,
    patch: CapabilityPatch,
) -> Result<Capability, String> {
    let conn = db_conn(&app_handle)?;
    update_capability(&conn, &id, patch)
}

#[tauri::command]
pub fn capability_validate(
    app_handle: AppHandle,
    id: String,
) -> Result<CapabilityValidation, String> {
    let conn = db_conn(&app_handle)?;
    validate_capability(&conn, &id)
}

#[tauri::command]
pub fn capability_promote(app_handle: AppHandle, id: String) -> Result<Capability, String> {
    let conn = db_conn(&app_handle)?;
    promote_capability(&conn, &id)
}

#[tauri::command]
pub fn capability_set_status(
    app_handle: AppHandle,
    id: String,
    status: String,
) -> Result<Capability, String> {
    let conn = db_conn(&app_handle)?;
    set_capability_status(&conn, &id, &status)
}

#[tauri::command]
pub async fn capability_run(
    app_handle: AppHandle,
    id: String,
    input: Option<Value>,
) -> Result<CapabilityRunResult, String> {
    let load_app = app_handle.clone();
    let load_id = id.clone();
    let cap = tauri::async_runtime::spawn_blocking(move || {
        let conn = db_conn(&load_app)?;
        require_capability(&conn, &load_id)
    })
    .await
    .map_err(|e| format!("capability_run join failed: {e}"))??;

    let input_value = input.unwrap_or(Value::Null);
    let input_json = serde_json::to_string(&input_value)
        .map_err(|e| format!("invalid capability input: {e}"))?;
    let execution = execute_capability(&cap, &input_value, &input_json).await;

    let record_app = app_handle;
    let record_id = id;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db_conn(&record_app)?;
        record_capability_run(&conn, &record_id, &input_json, &execution)
    })
    .await
    .map_err(|e| format!("capability_run join failed: {e}"))?
}

#[tauri::command]
pub fn capability_versions(
    app_handle: AppHandle,
    id: String,
) -> Result<Vec<CapabilityVersion>, String> {
    let conn = db_conn(&app_handle)?;
    list_capability_versions(&conn, &id)
}

#[tauri::command]
pub fn capability_rollback(
    app_handle: AppHandle,
    id: String,
    version: i64,
) -> Result<Capability, String> {
    let conn = db_conn(&app_handle)?;
    rollback_capability(&conn, &id, version)
}

#[tauri::command]
pub fn capability_export(app_handle: AppHandle, id: String) -> Result<String, String> {
    let conn = db_conn(&app_handle)?;
    export_capability(&conn, &id)
}

#[tauri::command]
pub fn capability_delete(app_handle: AppHandle, id: String) -> Result<bool, String> {
    let conn = db_conn(&app_handle)?;
    delete_capability(&conn, &id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        ensure_schema(&conn).expect("capability schema");
        conn
    }

    fn skill_input(name: &str) -> CapabilityCreateInput {
        CapabilityCreateInput {
            name: name.to_string(),
            kind: "skill".to_string(),
            description: "A reusable skill".to_string(),
            schema_json: "{\"type\":\"object\"}".to_string(),
            source: "Do the thing carefully.".to_string(),
            language: "markdown".to_string(),
            entrypoint: String::new(),
            tests_json: None,
            provenance: "manual".to_string(),
            source_episode_ids: vec![],
            scope: None,
        }
    }

    fn script_input(name: &str, source: &str) -> CapabilityCreateInput {
        CapabilityCreateInput {
            name: name.to_string(),
            kind: "script".to_string(),
            description: "A small script".to_string(),
            schema_json: "{\"type\":\"object\"}".to_string(),
            source: source.to_string(),
            language: "javascript".to_string(),
            entrypoint: "main".to_string(),
            tests_json: None,
            provenance: "evo".to_string(),
            source_episode_ids: vec!["ep-1".to_string(), "ep-1".to_string(), "ep-2".to_string()],
            scope: Some("global".to_string()),
        }
    }

    #[test]
    fn crud_list_filters_and_duplicate_name_scope() {
        let conn = test_conn();
        let created = create_capability(&conn, skill_input("my-skill")).expect("create");
        assert!(created.id.starts_with("cap_"));
        assert_eq!(created.version, 1);
        assert_eq!(created.status, "candidate");
        assert_eq!(created.scope, "global");
        assert_eq!(created.provenance, "manual");
        assert!(created.validation_json.is_none());

        let duplicate = create_capability(&conn, skill_input("my-skill")).unwrap_err();
        assert!(duplicate.contains("already exists"), "{duplicate}");

        let mut other_scope = skill_input("my-skill");
        other_scope.scope = Some("C:/work/cap-scope-test".to_string());
        let scoped = create_capability(&conn, other_scope).expect("different scope");
        assert_ne!(scoped.scope, "global");

        let all = list_capabilities(&conn, None, None, None).expect("list all");
        assert_eq!(all.len(), 2);
        let global = list_capabilities(&conn, Some("global"), None, None).expect("global");
        assert_eq!(global.len(), 1);
        assert_eq!(global[0].id, created.id);
        let skills = list_capabilities(&conn, None, Some("skill"), Some("candidate")).expect("f");
        assert_eq!(skills.len(), 2);
        let promoted = list_capabilities(&conn, None, None, Some("promoted")).expect("f");
        assert!(promoted.is_empty());

        let detail = get_capability(&conn, &created.id).expect("detail");
        assert_eq!(detail.capability.id, created.id);
        assert_eq!(detail.versions.len(), 1);
        assert_eq_versions_start(&detail.versions);
        assert!(detail.validation.is_none());
        assert!(detail.runs.is_empty());

        assert!(delete_capability(&conn, &created.id).expect("delete"));
        assert!(!delete_capability(&conn, &created.id).expect("delete again"));
        assert!(get_capability(&conn, &created.id).is_err());
    }

    fn assert_eq_versions_start(versions: &[CapabilityVersion]) {
        assert_eq!(versions[0].version, 1);
        assert_eq!(versions[0].source, "Do the thing carefully.");
        assert!(versions[0].validation_json.is_none());
    }

    #[test]
    fn create_rejects_bad_name_kind_language_schema_size_and_secrets() {
        let conn = test_conn();

        let bad = skill_input("bad/name");
        assert!(create_capability(&conn, bad).is_err());

        let mut bad = skill_input("bad-name");
        bad.kind = "plugin".to_string();
        assert!(create_capability(&conn, bad).is_err());

        let mut bad = script_input("bad-lang", "console.log(1);");
        bad.language = "python".to_string();
        assert!(create_capability(&conn, bad).is_err());

        let mut bad = skill_input("bad-schema");
        bad.schema_json = "{not json".to_string();
        assert!(create_capability(&conn, bad).is_err());

        let mut bad = skill_input("bad-array-schema");
        bad.schema_json = "[1,2]".to_string();
        assert!(create_capability(&conn, bad).is_err());

        let mut bad = skill_input("too-big");
        bad.source = "x".repeat(MAX_SOURCE_BYTES + 1);
        assert!(create_capability(&conn, bad).is_err());

        let mut bad = skill_input("secret-skill");
        bad.source = "token = \"ghp_1234567890abcdef1234\"".to_string();
        let err = create_capability(&conn, bad).unwrap_err();
        assert!(err.contains("secret-like"), "{err}");

        let mut ok = script_input("episodes", "console.log(1);");
        ok.source_episode_ids = (0..50).map(|i| format!("ep-{i}")).collect();
        let cap = create_capability(&conn, ok).expect("episodes truncated");
        assert_eq!(cap.source_episode_ids.len(), MAX_SOURCE_EPISODES);
        assert_eq!(cap.source_episode_ids[0], "ep-0");
    }

    #[test]
    fn validate_source_schema_content_and_secret_rules() {
        let skill =
            capability_validate_source("skill", "markdown", "Useful body", "{\"type\":\"object\"}")
                .expect("skill validation");
        assert!(skill.ok, "{:?}", skill.errors);
        assert_eq_validator(&skill);

        let empty = capability_validate_source("skill", "markdown", "", "{}").expect("empty");
        assert!(!empty.ok);
        assert!(!empty.errors.is_empty());

        let bad_schema =
            capability_validate_source("skill", "markdown", "body", "{broken").expect("schema");
        assert!(!bad_schema.ok);
        assert!(bad_schema.errors.iter().any(|e| e.contains("schema_json")));

        let secret = capability_validate_source(
            "skill",
            "markdown",
            "const key = \"AKIA1234567890ABCDEF\";",
            "{}",
        )
        .expect("secret");
        assert!(!secret.ok);
        assert!(
            secret.errors.iter().any(|e| e.contains("secret-like")),
            "{:?}",
            secret.errors
        );

        let secret_schema = capability_validate_source(
            "skill",
            "markdown",
            "body",
            "{\"token\":\"ghp_1234567890abcdef1234\"}",
        )
        .expect("secret schema");
        assert!(!secret_schema.ok);
        assert!(secret_schema
            .errors
            .iter()
            .any(|e| e.contains("secret-like")));
    }

    fn assert_eq_validator(validation: &CapabilityValidation) {
        assert_eq!(validation.validator, "schema+content");
        assert!(validation.checked_at_ms > 0);
    }

    #[test]
    fn script_validation_uses_node_or_reports_honest_error() {
        let valid = capability_validate_source(
            "script",
            "javascript",
            "const value = 1;\nconsole.log(value);",
            "{\"type\":\"object\"}",
        );
        match valid {
            Ok(validation) => {
                assert!(validation.ok, "{:?}", validation.errors);
                assert_eq!(validation.validator, "schema+node-check");
                let invalid =
                    capability_validate_source("script", "javascript", "const value = ;", "{}")
                        .expect("invalid syntax still returns a validation result");
                assert!(!invalid.ok);
                assert!(
                    invalid
                        .errors
                        .iter()
                        .any(|e| e.to_lowercase().contains("syntax")),
                    "{:?}",
                    invalid.errors
                );
            }
            Err(error) => {
                assert!(error.contains("Node runtime unavailable"), "{error}");
            }
        }
    }

    #[test]
    fn update_versioning_reset_and_metadata_only_patch() {
        let conn = test_conn();
        let cap = create_capability(&conn, skill_input("versioned")).expect("create");
        assert_eq!(cap.version, 1);

        let metadata = update_capability(
            &conn,
            &cap.id,
            CapabilityPatch {
                description: Some("Updated description".to_string()),
                ..Default::default()
            },
        )
        .expect("metadata patch");
        assert_eq!(metadata.version, 1);
        assert_eq!(metadata.status, "candidate");
        assert_eq!(metadata.description, "Updated description");

        let changed = update_capability(
            &conn,
            &cap.id,
            CapabilityPatch {
                source: Some("New source body.".to_string()),
                schema_json: Some("{\"type\":\"object\",\"required\":[\"q\"]}".to_string()),
                ..Default::default()
            },
        )
        .expect("content patch");
        assert_eq!(changed.version, 2);
        assert_eq!(changed.status, "candidate");
        assert!(changed.validation_json.is_none());
        let versions = list_capability_versions(&conn, &cap.id).expect("versions");
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].version, 1);
        assert_eq!(versions[1].version, 2);
        assert_eq!(versions[1].source, "New source body.");

        let validated = validate_capability(&conn, &cap.id).expect("validate");
        assert!(validated.ok);
        let after_validate = require_capability(&conn, &cap.id).expect("after validate");
        assert_eq!(after_validate.status, "validated");
        assert_eq!(
            parse_validation(after_validate.validation_json.as_deref())
                .expect("stored validation")
                .ok,
            true
        );

        let reset = update_capability(
            &conn,
            &cap.id,
            CapabilityPatch {
                source: Some("Third source body.".to_string()),
                ..Default::default()
            },
        )
        .expect("reset");
        assert_eq!(reset.version, 3);
        assert_eq!(reset.status, "candidate");
        assert!(reset.validation_json.is_none());
    }

    #[test]
    fn promotion_rules_and_status_transitions() {
        let conn = test_conn();
        let cap = create_capability(&conn, skill_input("promotable")).expect("create");
        let err = promote_capability(&conn, &cap.id).unwrap_err();
        assert!(err.contains("validated"), "{err}");

        let validation = validate_capability(&conn, &cap.id).expect("validate");
        assert!(validation.ok);
        let promoted = promote_capability(&conn, &cap.id).expect("promote");
        assert_eq!(promoted.status, "promoted");
        assert_eq!(promoted.version, 2);
        let versions = list_capability_versions(&conn, &cap.id).expect("versions");
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[1].version, 2);
        assert!(versions[1].validation_json.is_some());

        let err = set_capability_status(&conn, &cap.id, "promoted").unwrap_err();
        assert!(err.contains("capability_promote"), "{err}");

        let disabled = set_capability_status(&conn, &cap.id, "disabled").expect("disable");
        assert_eq!(disabled.status, "disabled");
        let rejected = set_capability_status(&conn, &cap.id, "rejected").expect("reject");
        assert_eq!(rejected.status, "rejected");
        let candidate = set_capability_status(&conn, &cap.id, "candidate").expect("reopen");
        assert_eq!(candidate.status, "candidate");
        let err = set_capability_status(&conn, &cap.id, "bogus").unwrap_err();
        assert!(err.contains("invalid capability status"), "{err}");

        // A failed validation cannot become validated or promoted.
        let invalid = create_capability(
            &conn,
            CapabilityCreateInput {
                source: String::new(),
                description: String::new(),
                schema_json: "{}".to_string(),
                ..skill_input("empty-skill")
            },
        )
        .expect("candidate with empty content is allowed until validation");
        let validation = validate_capability(&conn, &invalid.id).expect("validate empty");
        assert!(!validation.ok);
        let after = require_capability(&conn, &invalid.id).expect("still there");
        assert_eq!(after.status, "candidate");
        assert!(promote_capability(&conn, &invalid.id).is_err());
        assert!(set_capability_status(&conn, &invalid.id, "validated").is_err());
    }

    #[test]
    fn rollback_restores_previous_source_as_new_candidate_version() {
        let conn = test_conn();
        let cap = create_capability(&conn, skill_input("rollback")).expect("create");
        update_capability(
            &conn,
            &cap.id,
            CapabilityPatch {
                source: Some("Second version.".to_string()),
                ..Default::default()
            },
        )
        .expect("update");
        assert_eq!(require_capability(&conn, &cap.id).unwrap().version, 2);

        let restored = rollback_capability(&conn, &cap.id, 1).expect("rollback");
        assert_eq!(restored.source, "Do the thing carefully.");
        assert_eq!(restored.version, 3);
        assert_eq!(restored.status, "candidate");
        let versions = list_capability_versions(&conn, &cap.id).expect("versions");
        assert_eq!(versions.len(), 3);
        assert_eq!(versions[2].version, 3);
        assert_eq!(versions[2].source, "Do the thing carefully.");

        let err = rollback_capability(&conn, &cap.id, 99).unwrap_err();
        assert!(err.contains("no version 99"), "{err}");
    }

    #[test]
    fn export_is_sanitized_and_redacts_legacy_secrets() {
        let conn = test_conn();
        let cap = create_capability(&conn, skill_input("exportable")).expect("create");
        let exported = export_capability(&conn, &cap.id).expect("export");
        let parsed: Value = serde_json::from_str(&exported).expect("json");
        assert_eq!(parsed["format"], "haru.capability.v1");
        assert_eq!(parsed["name"], "exportable");
        assert_eq!(parsed["source"], "Do the thing carefully.");
        assert!(parsed.get("runs").is_none());

        // Simulate a legacy row that bypassed create-time rejection.
        conn.execute(
            "UPDATE haru_capabilities SET source = ?1 WHERE id = ?2",
            params!["token = \"ghp_1234567890abcdef1234\"", &cap.id],
        )
        .expect("inject legacy secret");
        let exported = export_capability(&conn, &cap.id).expect("export legacy");
        assert!(!exported.contains("ghp_1234567890abcdef1234"), "{exported}");
        assert!(exported.contains("[REDACTED]"), "{exported}");
    }

    #[test]
    fn validation_failure_on_stored_secret_is_honest() {
        let conn = test_conn();
        let cap = create_capability(&conn, skill_input("legacy-secret")).expect("create");
        conn.execute(
            "UPDATE haru_capabilities SET source = ?1 WHERE id = ?2",
            params!["key = \"ghp_1234567890abcdef1234\"", &cap.id],
        )
        .expect("inject");
        let validation = validate_capability(&conn, &cap.id).expect("validation");
        assert!(!validation.ok);
        assert!(validation.errors.iter().any(|e| e.contains("secret-like")));
        let after = require_capability(&conn, &cap.id).unwrap();
        assert_eq!(after.status, "candidate");
    }

    #[tokio::test]
    async fn run_failure_is_honest_and_recorded() {
        let conn = test_conn();

        // Non-code kinds have no executable runtime.
        let skill = create_capability(&conn, skill_input("run-skill")).expect("create skill");
        assert!(validate_capability(&conn, &skill.id).expect("validate").ok);
        let skill = promote_capability(&conn, &skill.id).expect("promote skill");
        let input = Value::Null;
        let execution = execute_capability(&skill, &input, "null").await;
        assert!(!execution.ok);
        assert_eq!(execution.status, "unsupported");
        assert!(
            execution
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("runtime execution unavailable"),
            "{:?}",
            execution.error
        );
        let recorded =
            record_capability_run(&conn, &skill.id, "null", &execution).expect("record run");
        assert!(!recorded.ok);
        assert_eq!(recorded.status, "unsupported");
        let detail = get_capability(&conn, &skill.id).expect("detail");
        assert_eq!(detail.runs.len(), 1);
        assert_eq!(detail.runs[0].id, recorded.id);

        // A script that is not promoted cannot run.
        let script = create_capability(&conn, script_input("run-candidate", "console.log(1);"))
            .expect("create script");
        let execution = execute_capability(&script, &input, "null").await;
        assert!(!execution.ok);
        assert_eq!(execution.status, "error");
        assert!(
            execution
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("not promoted"),
            "{:?}",
            execution.error
        );
    }

    #[tokio::test]
    async fn promoted_script_runs_in_code_mode_sandbox_when_node_is_available() {
        if resolve_node_runtime().is_none() {
            eprintln!("skipping promoted script run test: Node is unavailable");
            return;
        }
        let conn = test_conn();
        let source = "console.log(JSON.stringify(globalThis.__HARU_CAPABILITY_INPUT__));";
        let cap = create_capability(&conn, script_input("run-script", source)).expect("create");
        let validation = validate_capability(&conn, &cap.id).expect("validate");
        assert!(validation.ok, "{:?}", validation.errors);
        let promoted = promote_capability(&conn, &cap.id).expect("promote");

        let input = json!({"value": 42});
        let input_json = serde_json::to_string(&input).expect("input json");
        let execution = execute_capability(&promoted, &input, &input_json).await;
        if !execution.ok && execution.status == "unsupported" {
            // Node may exist for syntax checks but lack the Code Mode runtime.
            assert!(execution
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("runtime execution unavailable"));
            return;
        }
        assert!(execution.ok, "{execution:?}");
        assert_eq!(execution.status, "ok");
        assert!(
            execution.output.contains("\"value\":42"),
            "{}",
            execution.output
        );
        let recorded =
            record_capability_run(&conn, &promoted.id, &input_json, &execution).expect("record");
        assert!(recorded.ok);
        let detail = get_capability(&conn, &promoted.id).expect("detail");
        assert_eq!(detail.runs.len(), 1);
        assert!(detail.runs[0].output_json.contains("\"value\":42"));
    }

    #[test]
    fn run_rows_have_bounded_retention_and_bounded_output() {
        let conn = test_conn();
        let cap = create_capability(&conn, skill_input("bounded-runs")).expect("create");
        let big = "a".repeat(MAX_RUN_OUTPUT_BYTES + 500);
        let execution = CapabilityExecution {
            status: "ok".to_string(),
            ok: true,
            output: big,
            error: None,
            duration_ms: 1,
        };
        let mut last_id = String::new();
        for _ in 0..(MAX_RUNS_PER_CAPABILITY + 7) {
            let recorded =
                record_capability_run(&conn, &cap.id, "null", &execution).expect("record");
            last_id = recorded.id;
        }
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM haru_capability_runs WHERE capability_id = ?1",
                params![&cap.id],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(count, MAX_RUNS_PER_CAPABILITY);
        let detail = get_capability(&conn, &cap.id).expect("detail");
        assert_eq!(detail.runs.len(), 20);
        assert_eq!(detail.runs[0].id, last_id);
        assert!(detail.runs[0].output_json.len() <= MAX_RUN_OUTPUT_BYTES);
        assert!(detail.runs[0].output_json.contains("[truncated]"));
    }
}
