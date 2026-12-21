//! Artifact data model, validation bounds and RFC 7396 JSON Merge Patch.
//!
//! Everything stored in the global artifact tables crosses these validators:
//! source is capped at 512 KiB, state/references are bounded JSON, permissions
//! are an allow-list and dependencies are bounded unique strings. The default
//! permission set is the safe `["read"]`; execution is never implied unless the
//! artifact explicitly asks for it or its renderer is a known sandbox format.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const MAX_SOURCE_BYTES: usize = 512 * 1024;
pub const MAX_STATE_BYTES: usize = 512 * 1024;
pub const MAX_REFERENCES_BYTES: usize = 128 * 1024;
pub const MAX_TITLE_BYTES: usize = 512;
pub const MAX_RENDERER_BYTES: usize = 64;
pub const MAX_PROJECT_DIR_BYTES: usize = 4096;
pub const MAX_ID_FIELD_BYTES: usize = 256;
pub const MAX_LIST_ITEMS: usize = 128;

pub const ALLOWED_TYPES: &[&str] = &[
    "canvas",
    "prototype",
    "visualization",
    "notebook",
    "workflow",
    "tool",
    "document",
    "excalidraw",
    "custom",
];

/// Permission strings an artifact may declare. Unknown values are rejected
/// rather than silently stored; `read` is the default safe set.
pub const ALLOWED_PERMISSIONS: &[&str] = &[
    "read",
    "write",
    "execute",
    "network",
    "filesystem",
    "clipboard",
    "storage",
];

pub const DEFAULT_PERMISSION: &str = "read";

pub fn default_renderer(artifact_type: &str) -> &'static str {
    match artifact_type {
        "prototype" => "html-sandbox",
        "canvas" => "canvas",
        "visualization" => "chart",
        "notebook" => "notebook",
        "workflow" => "workflow",
        "tool" => "tool",
        "document" => "markdown",
        "excalidraw" => "excalidraw",
        _ => "custom",
    }
}

pub fn is_legacy_id(id: &str) -> bool {
    id.starts_with("legacy-prototype:")
        || id.starts_with("legacy-component:")
        || id.starts_with("legacy-doc:")
}

pub fn normalize_dir(dir: &str) -> String {
    dir.replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

pub fn validate_artifact_id(id: &str) -> Result<String, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("Artifact id is required.".to_string());
    }
    if id.len() > MAX_ID_FIELD_BYTES {
        return Err(format!(
            "Artifact id is too long ({} bytes, max {}).",
            id.len(),
            MAX_ID_FIELD_BYTES
        ));
    }
    if id.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err("Artifact id contains invalid characters.".to_string());
    }
    Ok(id.to_string())
}

pub fn validate_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("Artifact title is required.".to_string());
    }
    if title.len() > MAX_TITLE_BYTES {
        return Err(format!(
            "Artifact title is too long ({} bytes, max {}).",
            title.len(),
            MAX_TITLE_BYTES
        ));
    }
    Ok(title.to_string())
}

pub fn validate_type(artifact_type: &str) -> Result<String, String> {
    let normalized = artifact_type.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(format!(
            "Artifact type is required; expected one of: {}.",
            ALLOWED_TYPES.join(", ")
        ));
    }
    if !ALLOWED_TYPES.contains(&normalized.as_str()) {
        return Err(format!(
            "Unsupported artifact type '{}'; expected one of: {}.",
            artifact_type.trim(),
            ALLOWED_TYPES.join(", ")
        ));
    }
    Ok(normalized)
}

pub fn validate_renderer(renderer: &str, artifact_type: &str) -> Result<String, String> {
    let trimmed = renderer.trim();
    let normalized = if trimmed.is_empty() {
        default_renderer(artifact_type).to_string()
    } else {
        trimmed.to_ascii_lowercase()
    };
    if normalized.len() > MAX_RENDERER_BYTES {
        return Err(format!(
            "Renderer is too long ({} bytes, max {}).",
            normalized.len(),
            MAX_RENDERER_BYTES
        ));
    }
    if normalized.contains("..") {
        return Err("Renderer must not contain path traversal.".to_string());
    }
    if !normalized
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    {
        return Err(format!(
            "Renderer '{}' contains invalid characters (use letters, digits, '-', '_', '.', ':').",
            renderer.trim()
        ));
    }
    Ok(normalized)
}

pub fn validate_project_dir(project_dir: &str) -> Result<String, String> {
    let trimmed = project_dir.trim();
    if trimmed.len() > MAX_PROJECT_DIR_BYTES {
        return Err(format!(
            "project_dir is too long ({} bytes, max {}).",
            trimmed.len(),
            MAX_PROJECT_DIR_BYTES
        ));
    }
    if trimmed.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err("project_dir contains invalid characters.".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn validate_optional_id_field(value: Option<&str>, label: &str) -> Result<String, String> {
    let Some(value) = value else {
        return Ok(String::new());
    };
    let trimmed = value.trim();
    if trimmed.len() > MAX_ID_FIELD_BYTES {
        return Err(format!(
            "{label} is too long ({} bytes, max {}).",
            trimmed.len(),
            MAX_ID_FIELD_BYTES
        ));
    }
    if trimmed.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err(format!("{label} contains invalid characters."));
    }
    Ok(trimmed.to_string())
}

pub fn validate_source(source: &str) -> Result<String, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "Artifact source is too large ({} bytes, max {} bytes).",
            source.len(),
            MAX_SOURCE_BYTES
        ));
    }
    Ok(source.to_string())
}

pub fn validate_state(state: Value) -> Result<Value, String> {
    let state = if state.is_null() { json!({}) } else { state };
    let serialized = serde_json::to_string(&state)
        .map_err(|error| format!("State is not valid JSON: {error}"))?;
    if serialized.len() > MAX_STATE_BYTES {
        return Err(format!(
            "Artifact state is too large ({} bytes, max {} bytes).",
            serialized.len(),
            MAX_STATE_BYTES
        ));
    }
    Ok(state)
}

pub fn validate_permissions(permissions: Option<Vec<String>>) -> Result<Vec<String>, String> {
    let raw = permissions.unwrap_or_default();
    if raw.is_empty() {
        return Ok(vec![DEFAULT_PERMISSION.to_string()]);
    }
    if raw.len() > MAX_LIST_ITEMS {
        return Err(format!(
            "Too many permissions ({}; max {}).",
            raw.len(),
            MAX_LIST_ITEMS
        ));
    }
    let mut out = Vec::new();
    for item in raw {
        let normalized = item.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err("Permission entries must not be empty.".to_string());
        }
        if normalized.len() > 32 {
            return Err(format!("Permission '{}' is too long.", item.trim()));
        }
        if !ALLOWED_PERMISSIONS.contains(&normalized.as_str()) {
            return Err(format!(
                "Unsupported permission '{}'; allowed: {}.",
                item.trim(),
                ALLOWED_PERMISSIONS.join(", ")
            ));
        }
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    if out.is_empty() {
        out.push(DEFAULT_PERMISSION.to_string());
    }
    Ok(out)
}

pub fn validate_dependencies(dependencies: Vec<String>) -> Result<Vec<String>, String> {
    if dependencies.len() > MAX_LIST_ITEMS {
        return Err(format!(
            "Too many dependencies ({}; max {}).",
            dependencies.len(),
            MAX_LIST_ITEMS
        ));
    }
    let mut out: Vec<String> = Vec::new();
    for item in dependencies {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return Err("Dependency entries must not be empty.".to_string());
        }
        if trimmed.len() > MAX_ID_FIELD_BYTES {
            return Err(format!(
                "Dependency id is too long ({} bytes, max {}).",
                trimmed.len(),
                MAX_ID_FIELD_BYTES
            ));
        }
        if trimmed.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
            return Err("Dependency id contains invalid characters.".to_string());
        }
        if !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    Ok(out)
}

pub fn validate_references(references: Option<Value>) -> Result<Value, String> {
    let value = match references {
        None | Some(Value::Null) => Value::Array(Vec::new()),
        Some(value) => value,
    };
    let Value::Array(items) = &value else {
        return Err("Artifact references must be a JSON array.".to_string());
    };
    if items.len() > MAX_LIST_ITEMS {
        return Err(format!(
            "Too many references ({}; max {}).",
            items.len(),
            MAX_LIST_ITEMS
        ));
    }
    let serialized = serde_json::to_string(&value)
        .map_err(|error| format!("References are not valid JSON: {error}"))?;
    if serialized.len() > MAX_REFERENCES_BYTES {
        return Err(format!(
            "Artifact references are too large ({} bytes, max {} bytes).",
            serialized.len(),
            MAX_REFERENCES_BYTES
        ));
    }
    Ok(value)
}

/// RFC 7396 JSON Merge Patch.
///
/// Objects merge recursively, `null` removes a member, and any non-object
/// patch (including arrays and scalars) replaces the target. A non-object
/// target is treated as `{}` when the patch is an object.
pub fn merge_patch(target: &Value, patch: &Value) -> Value {
    match patch {
        Value::Object(patch_map) => {
            let mut out: Map<String, Value> = match target {
                Value::Object(map) => map.clone(),
                _ => Map::new(),
            };
            for (key, value) in patch_map {
                if value.is_null() {
                    out.remove(key);
                } else {
                    let current = out.get(key).cloned().unwrap_or(Value::Null);
                    out.insert(key.clone(), merge_patch(&current, value));
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

pub fn renderer_is_sandbox_allowed(renderer: &str) -> bool {
    let renderer = renderer.trim().to_ascii_lowercase();
    if renderer.starts_with("html-") || renderer.starts_with("sandbox-") {
        return true;
    }
    matches!(
        renderer.as_str(),
        "html"
            | "sandbox"
            | "canvas"
            | "markdown"
            | "mermaid"
            | "svg"
            | "chart"
            | "notebook"
            | "workflow"
            | "prototype"
            | "legacy-html"
            | "legacy-component"
    )
}

fn null_as_empty_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactCreateInput {
    #[serde(default, deserialize_with = "null_as_empty_string")]
    pub title: String,
    #[serde(rename = "type", default, deserialize_with = "null_as_empty_string")]
    pub artifact_type: String,
    #[serde(default, deserialize_with = "null_as_empty_string")]
    pub renderer: String,
    #[serde(default, deserialize_with = "null_as_empty_string")]
    pub source: String,
    #[serde(default)]
    pub state: Value,
    #[serde(default, deserialize_with = "null_as_empty_string")]
    pub project_dir: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub dependencies: Option<Vec<String>>,
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
    #[serde(default)]
    pub references: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtifactUpdateInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(rename = "type", default)]
    pub artifact_type: Option<String>,
    #[serde(default)]
    pub renderer: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub state: Option<Value>,
    #[serde(default)]
    pub project_dir: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub dependencies: Option<Vec<String>>,
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
    #[serde(default)]
    pub references: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactSummary {
    pub id: String,
    pub project_dir: String,
    pub session_id: String,
    pub agent_id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub artifact_type: String,
    pub renderer: String,
    pub version: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactDetail {
    pub id: String,
    pub project_dir: String,
    pub session_id: String,
    pub agent_id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub artifact_type: String,
    pub renderer: String,
    pub version: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_source: Option<String>,
    pub source: String,
    pub state: Value,
    pub dependencies: Vec<String>,
    pub permissions: Vec<String>,
    pub references: Value,
    pub versions_count: i64,
}

impl ArtifactDetail {
    pub fn summary(&self) -> ArtifactSummary {
        ArtifactSummary {
            id: self.id.clone(),
            project_dir: self.project_dir.clone(),
            session_id: self.session_id.clone(),
            agent_id: self.agent_id.clone(),
            title: self.title.clone(),
            artifact_type: self.artifact_type.clone(),
            renderer: self.renderer.clone(),
            version: self.version,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            read_only: self.read_only,
            legacy_source: self.legacy_source.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactVersion {
    pub id: String,
    pub artifact_id: String,
    pub version: i64,
    pub title: String,
    #[serde(rename = "type")]
    pub artifact_type: String,
    pub renderer: String,
    pub source: String,
    pub state: Value,
    pub dependencies: Vec<String>,
    pub permissions: Vec<String>,
    pub references: Value,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactLink {
    pub id: String,
    pub from_artifact_id: String,
    pub to_artifact_id: String,
    pub relation: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactExecution {
    pub mode: String,
    pub artifact_id: String,
    pub renderer: String,
    #[serde(rename = "type")]
    pub artifact_type: String,
    pub source: String,
    pub state: Value,
    pub permissions: Vec<String>,
    pub input: Value,
}

pub fn validate_link_relation(relation: Option<&str>) -> Result<String, String> {
    let normalized = relation
        .map(|r| r.trim().to_ascii_lowercase())
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "related".to_string());
    if normalized.len() > 64 {
        return Err("Link relation is too long (max 64 bytes).".to_string());
    }
    if !normalized
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    {
        return Err(format!(
            "Link relation '{}' contains invalid characters.",
            normalized
        ));
    }
    Ok(normalized)
}

pub fn relation_is_dependency(relation: &str) -> bool {
    matches!(
        relation,
        "depends_on" | "dependency" | "depends" | "uses" | "requires" | "imports"
    )
}
