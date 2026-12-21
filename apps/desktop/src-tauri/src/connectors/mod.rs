//! External connector framework for Aleph Code.
//!
//! Connectors let the harness and Crew members call real external services
//! (GitHub, Linear, Notion, Slack, Resend email, Twilio SMS, webhooks, Composio
//! and generic HTTP APIs). Non-secret configuration lives in the additive
//! `connectors` table; secrets are encrypted in the existing `app_secrets`
//! store under `connector:<id>:<field>` keys and are never returned by summary
//! or audit APIs. Every call is bounded (20s timeout, 64 KiB response cap) and
//! recorded in the bounded `connector_calls` audit table.

pub mod adapters;
pub mod audit;
pub mod kinds;
pub mod net;
pub mod secrets;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use tauri::AppHandle;

pub use audit::ConnectorCallLog;
pub use kinds::{ActionInfo, ActionParamInfo, ConfigFieldInfo, ConnectorKindInfo};

const MAX_CONFIG_BYTES: usize = 32 * 1024;
const MAX_SECRET_BYTES: usize = 16 * 1024;
const MAX_NAME_CHARS: usize = 120;
const MAX_BOT_IDS: usize = 200;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectorSummary {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub config_json: Value,
    pub enabled: bool,
    pub bot_ids: Vec<String>,
    /// Every secret field the connector kind defines.
    pub secret_fields: Vec<String>,
    /// Secret fields that currently have a stored non-empty value. Names only.
    pub configured_secrets: Vec<String>,
    pub has_secret: bool,
    pub has_secrets: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectorInput {
    pub kind: String,
    pub name: String,
    #[serde(default, alias = "config")]
    pub config_json: Value,
    #[serde(default)]
    pub secrets: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bot_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConnectorPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, alias = "config")]
    pub config_json: Option<Value>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub bot_ids: Option<Vec<String>>,
    #[serde(default)]
    pub secrets: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectorTestResult {
    pub connector_id: String,
    pub ok: bool,
    pub status: Option<u16>,
    pub message: String,
    pub latency_ms: i64,
    pub duration_ms: i64,
    pub details: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectorCallResult {
    pub connector_id: String,
    pub action: String,
    pub ok: bool,
    pub status: u16,
    pub body: Value,
    pub truncated: bool,
    pub duration_ms: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct StoredConnector {
    id: String,
    kind: String,
    name: String,
    config_json: Value,
    enabled: bool,
    bot_ids: Vec<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS connectors (
           id TEXT PRIMARY KEY,
           kind TEXT NOT NULL,
           name TEXT NOT NULL,
           config_json TEXT NOT NULL DEFAULT '{}',
           enabled INTEGER NOT NULL DEFAULT 1,
           bot_ids TEXT NOT NULL DEFAULT '[]',
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_connectors_kind ON connectors(kind);",
    )
    .map_err(|e| format!("Could not prepare connectors table: {e}"))?;
    secrets::ensure_secret_schema(conn)?;
    audit::ensure_audit_schema(conn)?;
    Ok(())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

// -- validation --------------------------------------------------------------

fn is_secretish_key(key: &str) -> bool {
    let normalized = key.trim().to_ascii_lowercase().replace('-', "_");
    matches!(
        normalized.as_str(),
        "token"
            | "api_key"
            | "apikey"
            | "password"
            | "passwd"
            | "secret"
            | "client_secret"
            | "auth_token"
            | "access_token"
            | "refresh_token"
            | "authorization"
            | "private_key"
            | "cookie"
            | "x_api_key"
    )
}

fn validate_no_secret_material(info: &ConnectorKindInfo, value: &Value) -> Result<(), String> {
    let secret_keys: Vec<String> = info
        .config_fields
        .iter()
        .filter(|field| field.secret)
        .map(|field| field.key.to_ascii_lowercase())
        .collect();
    fn walk(value: &Value, path: &str, secret_keys: &[String]) -> Result<(), String> {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    let lower = key.to_ascii_lowercase();
                    let child_path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    if secret_keys.iter().any(|secret| secret == &lower) || is_secretish_key(key) {
                        return Err(format!(
                            "Config field '{child_path}' looks like a secret. Store secrets through the connector's secrets map or connector_set_secret, not config_json."
                        ));
                    }
                    walk(child, &child_path, secret_keys)?;
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    walk(item, &format!("{path}[{index}]"), secret_keys)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    walk(value, "", &secret_keys)
}

fn config_string(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn validate_kind_config(info: &ConnectorKindInfo, config: &Value) -> Result<(), String> {
    // Every declared non-secret config field is a string (complex fields are
    // validated below).
    for field in info.config_fields.iter().filter(|field| !field.secret) {
        if let Some(value) = config.get(&field.key) {
            if value.is_null() {
                continue;
            }
            if matches!(field.key.as_str(), "headers" | "body_template") {
                continue;
            }
            if !value.is_string() {
                return Err(format!("Config field '{}' must be a string.", field.key));
            }
        }
    }
    if let Some(allow_private) = config.get("allow_private") {
        if !allow_private.is_null() && !allow_private.is_boolean() {
            return Err("Config field 'allow_private' must be a boolean.".to_string());
        }
    }
    match info.id.as_str() {
        "webhook" => {
            let raw_url = config_string(config, "url")
                .ok_or_else(|| "Webhook connector requires config field 'url'.".to_string())?;
            let allow_private = config
                .get("allow_private")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            net::validate_url(&raw_url, allow_private)?;
            adapters::validate_headers_config(config)?;
            if let Some(template) = config.get("body_template") {
                if !template.is_null()
                    && !(template.is_string() || template.is_object() || template.is_array())
                {
                    return Err(
                        "Config field 'body_template' must be a JSON object/array or template string."
                            .to_string(),
                    );
                }
            }
        }
        "http" => {
            let raw_base = config_string(config, "base_url")
                .ok_or_else(|| "HTTP connector requires config field 'base_url'.".to_string())?;
            let allow_private = config
                .get("allow_private")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            net::validate_url(&raw_base, allow_private)?;
            adapters::validate_headers_config(config)?;
            for key in ["auth_header", "auth_scheme", "api_key_header"] {
                if let Some(value) = config_string(config, key) {
                    if value.contains('\r') || value.contains('\n') {
                        return Err(format!("Config field '{key}' contains a newline."));
                    }
                }
            }
        }
        "composio" => {
            let allow_private = config
                .get("allow_private")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(base) = config_string(config, "base_url") {
                net::validate_url(&base, allow_private)?;
            }
            if let Some(path) = config_string(config, "execute_path") {
                if !path.starts_with('/') {
                    return Err("Config field 'execute_path' must start with '/'.".to_string());
                }
                if path.chars().any(|c| c.is_control() || c.is_whitespace()) {
                    return Err("Config field 'execute_path' contains invalid whitespace/control characters.".to_string());
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Validate and normalize a connector config object. Null becomes `{}`; a JSON
/// string containing an object is accepted for form-driven callers.
pub fn validate_config(kind: &str, config: &Value) -> Result<Value, String> {
    let info = kinds::find(kind).ok_or_else(|| {
        format!(
            "Unknown connector kind '{}'. Available kinds: {}.",
            kind.trim(),
            kinds::ids().join(", ")
        )
    })?;
    let value = match config {
        Value::Null => serde_json::json!({}),
        Value::String(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str::<Value>(trimmed)
                    .map_err(|_| "Connector config must be a JSON object.".to_string())?
            }
        }
        other => other.clone(),
    };
    let object = value
        .as_object()
        .ok_or_else(|| "Connector config must be a JSON object.".to_string())?;
    validate_no_secret_material(&info, &value)?;
    let serialized = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    if serialized.len() > MAX_CONFIG_BYTES {
        return Err(format!(
            "Connector config is too large ({} bytes; limit {MAX_CONFIG_BYTES}).",
            serialized.len()
        ));
    }
    for field in info
        .config_fields
        .iter()
        .filter(|field| !field.secret && field.required)
    {
        let present = object
            .get(&field.key)
            .map(|value| match value {
                Value::String(text) => !text.trim().is_empty(),
                Value::Bool(_) => true,
                _ => false,
            })
            .unwrap_or(false);
        if !present {
            return Err(format!(
                "{} connector requires config field '{}' ({}).",
                info.name, field.key, field.label
            ));
        }
    }
    validate_kind_config(&info, &value)?;
    Ok(value)
}

fn normalize_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Connector name cannot be empty.".to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "Connector name is too long ({} characters; limit {MAX_NAME_CHARS}).",
            name.chars().count()
        ));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("Connector name contains control characters.".to_string());
    }
    Ok(name.to_string())
}

fn normalize_bot_ids(ids: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() {
            continue;
        }
        if id.len() > 128 || id.chars().any(|c| c.is_control()) {
            return Err(format!("Invalid Crew bot id '{id}'."));
        }
        if !out.iter().any(|existing| existing == id) {
            out.push(id.to_string());
        }
    }
    if out.len() > MAX_BOT_IDS {
        return Err(format!(
            "Too many allowed Crew bot ids ({}; limit {MAX_BOT_IDS}).",
            out.len()
        ));
    }
    Ok(out)
}

fn validate_secret_value(field: &str, value: &str) -> Result<(), String> {
    if value.len() > MAX_SECRET_BYTES {
        return Err(format!(
            "Secret '{field}' is too long ({} bytes; limit {MAX_SECRET_BYTES}).",
            value.len()
        ));
    }
    if value.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err(format!(
            "Secret '{field}' contains an invalid newline or null character."
        ));
    }
    Ok(())
}

fn validate_secret_map(
    info: &ConnectorKindInfo,
    secrets: &HashMap<String, String>,
) -> Result<Vec<(String, String)>, String> {
    let allowed: Vec<&str> = info
        .config_fields
        .iter()
        .filter(|field| field.secret)
        .map(|field| field.key.as_str())
        .collect();
    let mut out = Vec::new();
    for (field, value) in secrets {
        let field = field.trim();
        if !allowed.contains(&field) {
            return Err(format!(
                "Unknown secret field '{}' for connector kind '{}'. Allowed: {}.",
                field,
                info.id,
                if allowed.is_empty() {
                    "none".to_string()
                } else {
                    allowed.join(", ")
                }
            ));
        }
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        validate_secret_value(field, value)?;
        out.push((field.to_string(), value.to_string()));
    }
    Ok(out)
}

// -- database CRUD (connection-level, unit-testable) -------------------------

fn parse_json_object(raw: &str) -> Value {
    serde_json::from_str::<Value>(raw).unwrap_or_else(|_| serde_json::json!({}))
}

fn parse_bot_ids(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn row_to_stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredConnector> {
    let config_raw: String = row.get(3)?;
    let bot_ids_raw: String = row.get(5)?;
    Ok(StoredConnector {
        id: row.get(0)?,
        kind: row.get(1)?,
        name: row.get(2)?,
        config_json: parse_json_object(&config_raw),
        enabled: row.get::<_, i64>(4)? != 0,
        bot_ids: parse_bot_ids(&bot_ids_raw),
        created_at_ms: row.get(6)?,
        updated_at_ms: row.get(7)?,
    })
}

const CONNECTOR_COLUMNS: &str =
    "id, kind, name, config_json, enabled, bot_ids, created_at_ms, updated_at_ms";

fn get_stored(conn: &Connection, id: &str) -> Result<Option<StoredConnector>, String> {
    conn.query_row(
        &format!("SELECT {CONNECTOR_COLUMNS} FROM connectors WHERE id = ?1"),
        params![id],
        row_to_stored,
    )
    .optional()
    .map_err(|e| format!("Could not read connector: {e}"))
}

fn find_stored(conn: &Connection, key: &str) -> Result<Option<StoredConnector>, String> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(None);
    }
    if let Some(stored) = get_stored(conn, key)? {
        return Ok(Some(stored));
    }
    conn.query_row(
        &format!(
            "SELECT {CONNECTOR_COLUMNS} FROM connectors
             WHERE lower(name) = lower(?1)
             ORDER BY created_at_ms ASC, rowid ASC LIMIT 1"
        ),
        params![key],
        row_to_stored,
    )
    .optional()
    .map_err(|e| format!("Could not read connector: {e}"))
}

fn summarize(conn: &Connection, stored: StoredConnector) -> Result<ConnectorSummary, String> {
    let info = kinds::find(&stored.kind);
    let secret_fields: Vec<String> = info
        .as_ref()
        .map(kinds::secret_field_keys)
        .unwrap_or_default();
    let configured_secrets = secrets::configured_secret_fields(conn, &stored.id, &secret_fields)?;
    let has_secret = !configured_secrets.is_empty();
    Ok(ConnectorSummary {
        id: stored.id,
        kind: stored.kind,
        name: stored.name,
        config_json: stored.config_json,
        enabled: stored.enabled,
        bot_ids: stored.bot_ids,
        secret_fields,
        configured_secrets,
        has_secret,
        has_secrets: has_secret,
        created_at_ms: stored.created_at_ms,
        updated_at_ms: stored.updated_at_ms,
    })
}

pub(crate) fn list_connectors_conn(conn: &Connection) -> Result<Vec<ConnectorSummary>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {CONNECTOR_COLUMNS} FROM connectors ORDER BY created_at_ms ASC, rowid ASC"
        ))
        .map_err(|e| format!("Could not list connectors: {e}"))?;
    let rows = stmt
        .query_map([], row_to_stored)
        .map_err(|e| format!("Could not list connectors: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Could not list connectors: {e}"))?;
    let mut out = Vec::with_capacity(rows.len());
    for stored in rows {
        out.push(summarize(conn, stored)?);
    }
    Ok(out)
}

pub(crate) fn create_connector_conn(
    conn: &Connection,
    input: ConnectorInput,
) -> Result<ConnectorSummary, String> {
    let kind = input.kind.trim().to_ascii_lowercase();
    let info = kinds::find(&kind).ok_or_else(|| {
        format!(
            "Unknown connector kind '{}'. Available kinds: {}.",
            input.kind.trim(),
            kinds::ids().join(", ")
        )
    })?;
    let name = normalize_name(&input.name)?;
    let config = validate_config(&info.id, &input.config_json)?;
    let bot_ids = normalize_bot_ids(&input.bot_ids)?;
    let secrets_to_set = validate_secret_map(&info, &input.secrets)?;
    let id = format!("conn-{}", uuid::Uuid::new_v4());
    let now = now_ms();
    let config_text = serde_json::to_string(&config).map_err(|e| e.to_string())?;
    let bot_ids_text = serde_json::to_string(&bot_ids).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO connectors
           (id, kind, name, config_json, enabled, bot_ids, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            info.id,
            name,
            config_text,
            if input.enabled { 1 } else { 0 },
            bot_ids_text,
            now,
            now
        ],
    )
    .map_err(|e| format!("Could not save connector: {e}"))?;
    for (field, value) in secrets_to_set {
        if let Err(error) = secrets::set_secret(conn, &id, &field, &value) {
            let _ = conn.execute("DELETE FROM connectors WHERE id = ?1", params![id]);
            return Err(error);
        }
    }
    let stored =
        get_stored(conn, &id)?.ok_or_else(|| "Connector was not persisted.".to_string())?;
    summarize(conn, stored)
}

pub(crate) fn update_connector_conn(
    conn: &Connection,
    id: &str,
    patch: ConnectorPatch,
) -> Result<ConnectorSummary, String> {
    let stored = get_stored(conn, id)?.ok_or_else(|| format!("Connector '{id}' not found."))?;
    let info = kinds::find(&stored.kind)
        .ok_or_else(|| format!("Connector '{id}' has unknown kind '{}'.", stored.kind))?;
    let name = match patch.name {
        Some(name) => normalize_name(&name)?,
        None => stored.name.clone(),
    };
    let config = match patch.config_json {
        Some(config) => validate_config(&stored.kind, &config)?,
        None => stored.config_json.clone(),
    };
    let enabled = patch.enabled.unwrap_or(stored.enabled);
    let bot_ids = match patch.bot_ids {
        Some(bot_ids) => normalize_bot_ids(&bot_ids)?,
        None => stored.bot_ids.clone(),
    };
    let secrets_to_set = match patch.secrets {
        Some(secrets_map) => validate_secret_map(&info, &secrets_map)?,
        None => Vec::new(),
    };
    let config_text = serde_json::to_string(&config).map_err(|e| e.to_string())?;
    let bot_ids_text = serde_json::to_string(&bot_ids).map_err(|e| e.to_string())?;
    let now = now_ms();
    conn.execute(
        "UPDATE connectors
            SET name = ?1, config_json = ?2, enabled = ?3, bot_ids = ?4, updated_at_ms = ?5
          WHERE id = ?6",
        params![
            name,
            config_text,
            if enabled { 1 } else { 0 },
            bot_ids_text,
            now,
            id
        ],
    )
    .map_err(|e| format!("Could not update connector: {e}"))?;
    for (field, value) in secrets_to_set {
        secrets::set_secret(conn, id, &field, &value)?;
    }
    let stored =
        get_stored(conn, id)?.ok_or_else(|| format!("Connector '{id}' not found after update."))?;
    summarize(conn, stored)
}

pub(crate) fn delete_connector_conn(conn: &Connection, id: &str) -> Result<bool, String> {
    let deleted = conn
        .execute("DELETE FROM connectors WHERE id = ?1", params![id])
        .map_err(|e| format!("Could not delete connector: {e}"))?;
    if deleted == 0 {
        return Ok(false);
    }
    secrets::delete_all_secrets(conn, id)?;
    Ok(true)
}

pub(crate) fn set_connector_secret_conn(
    conn: &Connection,
    id: &str,
    field: &str,
    value: &str,
) -> Result<ConnectorSummary, String> {
    let stored = get_stored(conn, id)?.ok_or_else(|| format!("Connector '{id}' not found."))?;
    let info = kinds::find(&stored.kind)
        .ok_or_else(|| format!("Connector '{id}' has unknown kind '{}'.", stored.kind))?;
    let field = field.trim();
    let allowed = kinds::secret_field_keys(&info);
    if !allowed.iter().any(|key| key == field) {
        return Err(format!(
            "Unknown secret field '{}' for connector kind '{}'. Allowed: {}.",
            field,
            info.id,
            if allowed.is_empty() {
                "none".to_string()
            } else {
                allowed.join(", ")
            }
        ));
    }
    let value = value.trim();
    if value.is_empty() {
        return Err("A connector secret cannot be empty.".to_string());
    }
    validate_secret_value(field, value)?;
    secrets::set_secret(conn, id, field, value)?;
    conn.execute(
        "UPDATE connectors SET updated_at_ms = ?1 WHERE id = ?2",
        params![now_ms(), id],
    )
    .map_err(|e| format!("Could not update connector: {e}"))?;
    let stored = get_stored(conn, id)?
        .ok_or_else(|| format!("Connector '{id}' not found after secret update."))?;
    summarize(conn, stored)
}

fn stored_and_secrets(
    conn: &Connection,
    id: &str,
) -> Result<(StoredConnector, BTreeMap<String, String>), String> {
    let stored = get_stored(conn, id)?.ok_or_else(|| format!("Connector '{id}' not found."))?;
    let info = kinds::find(&stored.kind)
        .ok_or_else(|| format!("Connector '{id}' has unknown kind '{}'.", stored.kind))?;
    let fields = kinds::secret_field_keys(&info);
    let values = secrets::load_secret_values(conn, &stored.id, &fields)?;
    Ok((stored, values))
}

fn redact_with_map(text: &str, secrets: &BTreeMap<String, String>) -> String {
    let values: Vec<String> = secrets.values().cloned().collect();
    net::redact_secrets(text, &values)
}

fn record_audit_best_effort(
    app: &AppHandle,
    connector_id: &str,
    action: &str,
    status: &str,
    detail: &str,
    duration_ms: i64,
) {
    let detail = net::truncate_chars(detail.trim(), 500);
    if let Ok(conn) = db_conn(app) {
        let _ = audit::record_call(&conn, connector_id, action, status, &detail, duration_ms);
    }
}

// -- per-Crew scope ----------------------------------------------------------

/// Whether a connector's `bot_ids` allow a requester.
///
/// * Empty `bot_ids` means everyone (all Crew members and all non-Crew sessions).
/// * Non-empty `bot_ids` restricts use to those bots.
/// * A non-Crew session (`None`) is allowed; Crew sessions are identified by
///   their bot id and checked against the list.
pub fn connector_scope_allows(bot_ids: &[String], requester_bot_id: Option<&str>) -> bool {
    if bot_ids.is_empty() {
        return true;
    }
    match requester_bot_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(bot) => bot_ids.iter().any(|allowed| allowed == bot),
        None => true,
    }
}

/// Session-derived Crew identity wins over an explicit `bot_id` argument so a
/// Crew session cannot escape its restriction by passing another bot's id.
fn resolve_requester_bot(session_bot: Option<&str>, explicit_bot: Option<&str>) -> Option<String> {
    if let Some(bot) = session_bot.map(str::trim).filter(|bot| !bot.is_empty()) {
        return Some(bot.to_string());
    }
    explicit_bot
        .map(str::trim)
        .filter(|bot| !bot.is_empty())
        .map(str::to_string)
}

/// Resolve the current Crew bot for a session: in-memory registered context
/// first, then the durable `haru_crew_tasks` row for that session id.
pub fn resolve_session_bot_id(app: &AppHandle, session_id: Option<&str>) -> Option<String> {
    let session_id = session_id?.trim();
    if session_id.is_empty() {
        return None;
    }
    if let Some(context) = crate::agent::bots::crew_session_context(session_id) {
        let bot_id = context.bot_id.trim();
        if !bot_id.is_empty() {
            return Some(bot_id.to_string());
        }
    }
    let conn = crate::db::get_global_db_connection(app).ok()?;
    let has_table: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'haru_crew_tasks'",
            [],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    if has_table.is_none() {
        return None;
    }
    conn.query_row(
        "SELECT bot_id FROM haru_crew_tasks
         WHERE session_id = ?1 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
        params![session_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .map(|bot_id| bot_id.trim().to_string())
    .filter(|bot_id| !bot_id.is_empty())
}

// -- execution ---------------------------------------------------------------

async fn call_connector_impl(
    app: &AppHandle,
    id: &str,
    action: &str,
    params: Value,
) -> Result<ConnectorCallResult, String> {
    let action = action.trim();
    if action.is_empty() {
        return Err("Connector action is required.".to_string());
    }
    let started = std::time::Instant::now();
    let (stored, secrets) = {
        let conn = db_conn(app)?;
        stored_and_secrets(&conn, id)?
    };
    if !stored.enabled {
        return Err(format!("Connector '{}' is disabled.", stored.name));
    }
    let params = match params {
        Value::Null => serde_json::json!({}),
        other => other,
    };
    let spec =
        match adapters::build_request(&stored.kind, &stored.config_json, &secrets, action, &params)
        {
            Ok(spec) => spec,
            Err(error) => {
                let message = redact_with_map(&error, &secrets);
                let elapsed = started.elapsed().as_millis() as i64;
                record_audit_best_effort(app, &stored.id, action, "error", &message, elapsed);
                return Err(message);
            }
        };
    let response = match adapters::execute_spec(&spec, &secrets).await {
        Ok(response) => response,
        Err(error) => {
            let message = redact_with_map(&error, &secrets);
            let elapsed = started.elapsed().as_millis() as i64;
            record_audit_best_effort(app, &stored.id, action, "error", &message, elapsed);
            return Err(message);
        }
    };
    let elapsed = started.elapsed().as_millis() as i64;
    let (ok, error) = adapters::response_ok(&stored.kind, response.status, &response.body);
    let error = error.map(|message| redact_with_map(&message, &secrets));
    let detail = if ok {
        format!(
            "status {} · {} bytes{}",
            response.status,
            response.bytes,
            if response.truncated {
                " (truncated)"
            } else {
                ""
            }
        )
    } else {
        error
            .clone()
            .unwrap_or_else(|| format!("HTTP {}", response.status))
    };
    record_audit_best_effort(
        app,
        &stored.id,
        action,
        if ok { "ok" } else { "error" },
        &detail,
        elapsed,
    );
    Ok(ConnectorCallResult {
        connector_id: stored.id,
        action: action.to_string(),
        ok,
        status: response.status,
        body: response.body,
        truncated: response.truncated,
        duration_ms: elapsed,
        error,
    })
}

// -- model-facing tool helpers ----------------------------------------------

/// `connector_list` model tool: available, enabled connectors scoped to the
/// current Crew member (when any), with actions metadata and secret presence.
/// Never includes secret values.
pub async fn agent_connector_list(
    app: &AppHandle,
    session_id: Option<&str>,
) -> Result<String, String> {
    let requester_bot = resolve_session_bot_id(app, session_id);
    let connectors = {
        let conn = db_conn(app)?;
        list_connectors_conn(&conn)?
    };
    let mut out = Vec::new();
    for connector in connectors {
        if !connector.enabled {
            continue;
        }
        if !connector_scope_allows(&connector.bot_ids, requester_bot.as_deref()) {
            continue;
        }
        let actions = kinds::find(&connector.kind)
            .map(|info| info.actions)
            .unwrap_or_default();
        out.push(serde_json::json!({
            "id": connector.id,
            "name": connector.name,
            "kind": connector.kind,
            "enabled": connector.enabled,
            "bot_ids": connector.bot_ids,
            "config_json": connector.config_json,
            "configured_secrets": connector.configured_secrets,
            "has_secrets": connector.has_secrets,
            "actions": actions,
        }));
    }
    serde_json::to_string_pretty(&serde_json::json!({ "connectors": out }))
        .map_err(|e| format!("Could not encode connector list: {e}"))
}

/// `connector_call` model tool: resolve a connector by id or name, enforce
/// enabled state and per-Crew scope, execute the action and return JSON.
pub async fn agent_connector_call(
    app: &AppHandle,
    session_id: Option<&str>,
    args: &Value,
) -> Result<String, String> {
    let connector_key = args
        .get("connector_id")
        .or_else(|| args.get("connectorId"))
        .or_else(|| args.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| "connector_call requires 'connector_id' or 'name'.".to_string())?;
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|action| !action.is_empty())
        .ok_or_else(|| "connector_call requires 'action'.".to_string())?;
    let params = args
        .get("params")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let explicit_bot = args
        .get("bot_id")
        .or_else(|| args.get("botId"))
        .and_then(Value::as_str);
    let session_bot = resolve_session_bot_id(app, session_id);
    let requester_bot = resolve_requester_bot(session_bot.as_deref(), explicit_bot);
    let stored = {
        let conn = db_conn(app)?;
        find_stored(&conn, connector_key)?
    }
    .ok_or_else(|| format!("Connector '{connector_key}' not found."))?;
    if !connector_scope_allows(&stored.bot_ids, requester_bot.as_deref()) {
        return Err(format!(
            "Connector '{}' is not available to this Crew member.",
            stored.name
        ));
    }
    if !stored.enabled {
        return Err(format!("Connector '{}' is disabled.", stored.name));
    }
    let result = call_connector_impl(app, &stored.id, action, params).await?;
    serde_json::to_string(&result).map_err(|e| format!("Could not encode connector result: {e}"))
}

// -- Tauri commands ----------------------------------------------------------

#[tauri::command]
pub fn connector_kinds() -> Vec<ConnectorKindInfo> {
    kinds::connector_kinds()
}

#[tauri::command]
pub fn connector_list(app_handle: AppHandle) -> Result<Vec<ConnectorSummary>, String> {
    let conn = db_conn(&app_handle)?;
    list_connectors_conn(&conn)
}

#[tauri::command]
pub fn connector_create(
    app_handle: AppHandle,
    input: ConnectorInput,
) -> Result<ConnectorSummary, String> {
    let conn = db_conn(&app_handle)?;
    create_connector_conn(&conn, input)
}

#[tauri::command]
pub fn connector_update(
    app_handle: AppHandle,
    id: String,
    patch: ConnectorPatch,
) -> Result<ConnectorSummary, String> {
    let conn = db_conn(&app_handle)?;
    update_connector_conn(&conn, &id, patch)
}

#[tauri::command]
pub fn connector_delete(app_handle: AppHandle, id: String) -> Result<bool, String> {
    let conn = db_conn(&app_handle)?;
    delete_connector_conn(&conn, &id)
}

#[tauri::command]
pub fn connector_set_secret(
    app_handle: AppHandle,
    id: String,
    field: String,
    value: String,
) -> Result<ConnectorSummary, String> {
    let conn = db_conn(&app_handle)?;
    set_connector_secret_conn(&conn, &id, &field, &value)
}

#[tauri::command]
pub async fn connector_test(
    app_handle: AppHandle,
    id: String,
) -> Result<ConnectorTestResult, String> {
    let started = std::time::Instant::now();
    let (stored, secrets) = {
        let conn = db_conn(&app_handle)?;
        stored_and_secrets(&conn, &id)?
    };
    let params = serde_json::json!({});
    let spec =
        match adapters::build_request(&stored.kind, &stored.config_json, &secrets, "test", &params)
        {
            Ok(spec) => spec,
            Err(error) => {
                let message = redact_with_map(&error, &secrets);
                let elapsed = started.elapsed().as_millis() as i64;
                record_audit_best_effort(
                    &app_handle,
                    &stored.id,
                    "test",
                    "error",
                    &message,
                    elapsed,
                );
                return Ok(ConnectorTestResult {
                    connector_id: stored.id,
                    ok: false,
                    status: None,
                    message,
                    latency_ms: elapsed,
                    duration_ms: elapsed,
                    details: None,
                });
            }
        };
    let response = match adapters::execute_spec(&spec, &secrets).await {
        Ok(response) => response,
        Err(error) => {
            let message = redact_with_map(&error, &secrets);
            let elapsed = started.elapsed().as_millis() as i64;
            record_audit_best_effort(&app_handle, &stored.id, "test", "error", &message, elapsed);
            return Ok(ConnectorTestResult {
                connector_id: stored.id,
                ok: false,
                status: None,
                message,
                latency_ms: elapsed,
                duration_ms: elapsed,
                details: None,
            });
        }
    };
    let elapsed = started.elapsed().as_millis() as i64;
    let (ok, error) = adapters::response_ok(&stored.kind, response.status, &response.body);
    let message = if ok {
        format!("Connection succeeded (HTTP {}).", response.status)
    } else {
        error
            .map(|error| redact_with_map(&error, &secrets))
            .unwrap_or_else(|| format!("HTTP {}", response.status))
    };
    record_audit_best_effort(
        &app_handle,
        &stored.id,
        "test",
        if ok { "ok" } else { "error" },
        &message,
        elapsed,
    );
    Ok(ConnectorTestResult {
        connector_id: stored.id,
        ok,
        status: Some(response.status),
        message,
        latency_ms: elapsed,
        duration_ms: elapsed,
        details: Some(serde_json::json!({
            "truncated": response.truncated,
            "bytes": response.bytes,
        })),
    })
}

#[tauri::command]
pub async fn connector_call(
    app_handle: AppHandle,
    id: String,
    action: String,
    params: Option<Value>,
) -> Result<ConnectorCallResult, String> {
    call_connector_impl(
        &app_handle,
        &id,
        &action,
        params.unwrap_or_else(|| serde_json::json!({})),
    )
    .await
}

#[tauri::command]
pub fn connector_audit_list(
    app_handle: AppHandle,
    connector_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<ConnectorCallLog>, String> {
    let conn = db_conn(&app_handle)?;
    audit::list_audit(
        &conn,
        connector_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty()),
        limit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn
    }

    fn github_input(name: &str, secrets: HashMap<String, String>) -> ConnectorInput {
        ConnectorInput {
            kind: "github".to_string(),
            name: name.to_string(),
            config_json: json!({ "owner": "acme", "repo": "app" }),
            secrets,
            enabled: true,
            bot_ids: Vec::new(),
        }
    }

    #[test]
    fn connector_kinds_metadata_is_complete_and_consistent() {
        let kinds = kinds::connector_kinds();
        let ids: Vec<String> = kinds.iter().map(|kind| kind.id.clone()).collect();
        for expected in [
            "github", "linear", "notion", "slack", "email", "sms", "webhook", "composio", "http",
        ] {
            assert!(
                ids.contains(&expected.to_string()),
                "missing kind {expected}"
            );
        }
        assert_eq!(kinds.len(), 9);
        for kind in &kinds {
            assert!(!kind.name.trim().is_empty());
            assert!(!kind.description.trim().is_empty());
            assert!(
                kind.actions.iter().any(|action| action.id == "test"),
                "{} must expose a test action",
                kind.id
            );
            let mut action_ids: Vec<&str> = kind.actions.iter().map(|a| a.id.as_str()).collect();
            let count = action_ids.len();
            action_ids.sort();
            action_ids.dedup();
            assert_eq!(count, action_ids.len(), "{} has duplicate actions", kind.id);
        }
        let github = kinds::find("github").unwrap();
        assert!(github
            .config_fields
            .iter()
            .any(|field| field.key == "token" && field.secret && field.required));
        let webhook = kinds::find("webhook").unwrap();
        assert!(webhook
            .config_fields
            .iter()
            .any(|field| field.key == "url" && field.required && !field.secret));
        assert!(kinds::find("nope").is_none());
    }

    #[test]
    fn config_validation_rejects_secret_material_and_unsafe_urls() {
        assert!(validate_config("nope", &json!({})).is_err());
        assert!(validate_config("github", &json!({ "token": "ghp_x" })).is_err());
        assert!(validate_config("github", &json!({ "owner": "a", "api_key": "x" })).is_err());
        assert!(validate_config("github", &json!([1, 2])).is_err());
        assert!(validate_config("github", &json!({ "owner": "a" })).is_ok());

        // Required config fields.
        assert!(validate_config("webhook", &json!({})).is_err());
        assert!(validate_config("http", &json!({})).is_err());
        assert!(validate_config("email", &json!({})).is_err());
        assert!(validate_config("sms", &json!({})).is_err());

        // Unsafe destinations are rejected on save.
        assert!(
            validate_config("webhook", &json!({ "url": "http://127.0.0.1:8080/hook" })).is_err()
        );
        assert!(validate_config(
            "webhook",
            &json!({ "url": "http://169.254.169.254/latest" })
        )
        .is_err());
        assert!(validate_config(
            "webhook",
            &json!({ "url": "http://127.0.0.1:8080/hook", "allow_private": true })
        )
        .is_ok());
        assert!(validate_config("http", &json!({ "base_url": "ftp://example.com" })).is_err());
        assert!(validate_config(
            "webhook",
            &json!({ "url": "https://hooks.example.com/x", "headers": { "Authorization": "Bearer nope" } })
        )
        .is_err());
        assert!(validate_config(
            "http",
            &json!({ "base_url": "https://api.example.com", "headers": "{\"X-Team\":\"ops\"}" })
        )
        .is_ok());
        assert!(validate_config("composio", &json!({ "execute_path": "tools/execute" })).is_err());

        // Oversized config.
        let big = "x".repeat(MAX_CONFIG_BYTES + 10);
        assert!(validate_config("github", &json!({ "owner": big })).is_err());
    }

    #[test]
    fn secret_masking_and_crud_lifecycle() {
        let conn = mem();
        let secret_value = "ghp_super_secret_value_123";
        let mut secrets = HashMap::new();
        secrets.insert("token".to_string(), secret_value.to_string());
        let created = create_connector_conn(&conn, github_input("GitHub work", secrets)).unwrap();
        assert_eq!(created.kind, "github");
        assert_eq!(created.name, "GitHub work");
        assert!(created.enabled);
        assert_eq!(created.secret_fields, vec!["token".to_string()]);
        assert_eq!(created.configured_secrets, vec!["token".to_string()]);
        assert!(created.has_secret);
        assert!(created.has_secrets);

        let summary_json = serde_json::to_string(&created).unwrap();
        assert!(
            !summary_json.contains(secret_value),
            "secret leaked in summary"
        );
        assert!(summary_json.contains("configured_secrets"));

        // Stored ciphertext is not plaintext and uses the connector key scheme.
        let stored: String = conn
            .query_row(
                "SELECT value_encrypted FROM app_secrets WHERE key = ?1",
                params![secrets::secret_key(&created.id, "token")],
                |row| row.get(0),
            )
            .unwrap();
        assert_ne!(stored, secret_value);
        assert!(!stored.contains(secret_value));

        let list = list_connectors_conn(&conn).unwrap();
        assert_eq!(list.len(), 1);
        assert!(!serde_json::to_string(&list).unwrap().contains(secret_value));

        // Update name/config/enabled/bot_ids and add a blank secret (ignored).
        let mut patch_secrets = HashMap::new();
        patch_secrets.insert("token".to_string(), "   ".to_string());
        let updated = update_connector_conn(
            &conn,
            &created.id,
            ConnectorPatch {
                name: Some("GitHub renamed".to_string()),
                config_json: Some(json!({ "owner": "acme", "repo": "other" })),
                enabled: Some(false),
                bot_ids: Some(vec![
                    "bot-a".to_string(),
                    "bot-a".to_string(),
                    " bot-b ".to_string(),
                ]),
                secrets: Some(patch_secrets),
            },
        )
        .unwrap();
        assert_eq!(updated.name, "GitHub renamed");
        assert_eq!(updated.config_json["repo"], "other");
        assert!(!updated.enabled);
        assert_eq!(
            updated.bot_ids,
            vec!["bot-a".to_string(), "bot-b".to_string()]
        );
        assert_eq!(updated.configured_secrets, vec!["token".to_string()]);

        // Setting a new secret replaces the value and keeps it masked.
        let after_secret =
            set_connector_secret_conn(&conn, &created.id, "token", "ghp_second_secret").unwrap();
        assert_eq!(after_secret.configured_secrets, vec!["token".to_string()]);
        assert!(!serde_json::to_string(&after_secret)
            .unwrap()
            .contains("ghp_second_secret"));
        let loaded =
            secrets::load_secret_values(&conn, &created.id, &["token".to_string()]).unwrap();
        assert_eq!(
            loaded.get("token").map(String::as_str),
            Some("ghp_second_secret")
        );

        // Unknown secret fields are rejected.
        assert!(set_connector_secret_conn(&conn, &created.id, "password", "x").is_err());
        assert!(set_connector_secret_conn(&conn, &created.id, "token", "  ").is_err());

        // Delete removes the connector and its encrypted secret rows.
        assert!(delete_connector_conn(&conn, &created.id).unwrap());
        assert!(!delete_connector_conn(&conn, &created.id).unwrap());
        assert!(list_connectors_conn(&conn).unwrap().is_empty());
        let remaining: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM app_secrets WHERE key LIKE ?1",
                params![format!("connector:{}:%", created.id)],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn create_rejects_unknown_secret_fields_and_bad_inputs() {
        let conn = mem();
        let mut secrets = HashMap::new();
        secrets.insert("password".to_string(), "x".to_string());
        assert!(create_connector_conn(&conn, github_input("bad", secrets)).is_err());

        let mut input = github_input("   ", HashMap::new());
        input.name = "   ".to_string();
        assert!(create_connector_conn(&conn, input).is_err());

        let input = ConnectorInput {
            kind: "webhook".to_string(),
            name: "Hook".to_string(),
            config_json: json!({ "url": "https://hooks.example.com/x" }),
            secrets: HashMap::new(),
            enabled: true,
            bot_ids: Vec::new(),
        };
        let created = create_connector_conn(&conn, input).unwrap();
        assert!(created.secret_fields.is_empty());
        assert!(created.configured_secrets.is_empty());
        assert!(!created.has_secret);

        // Updating a missing connector is an error; webhook has no secret fields.
        assert!(update_connector_conn(&conn, "missing", ConnectorPatch::default()).is_err());
        assert!(set_connector_secret_conn(&conn, &created.id, "token", "x").is_err());
    }

    #[test]
    fn per_crew_scope_rules_and_bot_resolution() {
        // Empty bot_ids = everyone.
        assert!(connector_scope_allows(&[], None));
        assert!(connector_scope_allows(&[], Some("bot-a")));
        // Restricted connector: listed bot allowed, other bot denied.
        let allowed = vec!["bot-a".to_string(), "bot-b".to_string()];
        assert!(connector_scope_allows(&allowed, Some("bot-a")));
        assert!(connector_scope_allows(&allowed, Some("bot-b")));
        assert!(!connector_scope_allows(&allowed, Some("bot-c")));
        // Non-Crew sessions (no bot id) are allowed.
        assert!(connector_scope_allows(&allowed, None));
        // Blank explicit ids are treated as absent.
        assert!(connector_scope_allows(&allowed, Some("  ")));

        // A Crew session's own bot wins over an explicit override.
        assert_eq!(
            resolve_requester_bot(Some("bot-crew"), Some("bot-other")).as_deref(),
            Some("bot-crew")
        );
        // Non-Crew callers may pass an explicit bot_id to scope themselves.
        assert_eq!(
            resolve_requester_bot(None, Some("bot-other")).as_deref(),
            Some("bot-other")
        );
        assert_eq!(resolve_requester_bot(None, Some("  ")), None);
    }
}
