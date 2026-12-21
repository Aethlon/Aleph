//! Persisted agent registry for the headless daemon.
//!
//! An entry here is a *configuration* for the existing task/orchestration
//! runners, not a second harness: a prompt to an agent is turned into a
//! [`crate::CreateTask`] (carrying the agent's instructions as a goal
//! preamble, its model selector, and its working directory) and handed to
//! the same `create_task` path every other task uses. The store only
//! remembers which tasks belong to which agent so
//! `GET /v1/agents/:id/tasks` can list them, across restarts.
//!
//! Profiles and task links are persisted as one JSON document in
//! `<data>/agents.json` (owner-only, written atomically via
//! [`crate::production::write_private_file`]). Every mutation is applied to
//! a copy, persisted, and only then committed in memory, so a failed write
//! never leaves memory and disk disagreeing.
//!
//! `GET /v1/agents` replaces the old static roster listing under `agents`;
//! the twelve-agent orchestrator roster is still returned under `roster`.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::extract::{ConnectInfo, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    authorized_header_cfg, display_path, json_error, lock_tasks, now_ms, unauthorized, AppState,
    Config, CreateTask,
};

const AGENTS_FILE: &str = "agents.json";
const AGENTS_FILE_VERSION: u32 = 1;
const MAX_AGENTS_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Registry bounds. Exceeding a field bound is a clean `400`; exceeding the
/// agent count is `429 limit_exceeded` (the same code the task cap uses).
pub(crate) const MAX_AGENTS: usize = 100;
const MAX_NAME_CHARS: usize = 128;
const MAX_DESCRIPTION_CHARS: usize = 2_000;
const MAX_PROVIDER_CHARS: usize = 128;
const MAX_MODEL_CHARS: usize = 256;
const MAX_SYSTEM_PROMPT_CHARS: usize = 32_000;
const MAX_CWD_CHARS: usize = 1_024;
const MAX_ID_CHARS: usize = 128;
/// Task links kept per agent; the oldest are dropped past this cap.
const MAX_TASK_LINKS_PER_AGENT: usize = 1_000;

const STATUS_ACTIVE: &str = "active";
const STATUS_DISABLED: &str = "disabled";
const STATUS_ARCHIVED: &str = "archived";

// ---------------------------------------------------------------------------
// Profile types.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct AgentProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default = "default_status")]
    pub status: String,
}

fn default_status() -> String {
    STATUS_ACTIVE.to_string()
}

/// Create request. `name` is the only required field; everything else has a
/// documented default (`""`, no parent, `active`). Unknown fields are
/// ignored, matching the other request structs in this crate.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct CreateAgent {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

/// Patch request: an absent field is left unchanged, `Some("")` clears a
/// text field, and `parent_id: null` (present) clears the parent while an
/// absent `parent_id` keeps it.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct UpdateAgent {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Custom (de)serialization so a present `null` (clear the parent)
    /// stays distinct from an absent field (keep it); plain nested
    /// `Option<Option<_>>` collapses both to `None` under serde.
    #[serde(default = "default_patch_parent", deserialize_with = "de_patch_parent")]
    pub parent_id: Option<Option<String>>,
    #[serde(default)]
    pub status: Option<String>,
}

fn default_patch_parent() -> Option<Option<String>> {
    None
}

fn de_patch_parent<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    <Option<String> as Deserialize>::deserialize(deserializer).map(Some)
}

/// Normalized create input (already trimmed / cwd-canonicalized).
#[derive(Debug, Clone, Default)]
pub(crate) struct AgentDraft {
    pub name: String,
    pub description: String,
    pub provider: String,
    pub model: String,
    pub system_prompt: String,
    pub cwd: String,
    pub parent_id: Option<String>,
    pub status: String,
}

/// Normalized patch input: `Some` means "set", `None` means "leave".
#[derive(Debug, Clone, Default)]
pub(crate) struct AgentPatch {
    pub name: Option<String>,
    pub description: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub system_prompt: Option<String>,
    pub cwd: Option<String>,
    pub parent_id: Option<Option<String>>,
    pub status: Option<String>,
}

impl AgentPatch {
    fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.description.is_none()
            && self.provider.is_none()
            && self.model.is_none()
            && self.system_prompt.is_none()
            && self.cwd.is_none()
            && self.parent_id.is_none()
            && self.status.is_none()
    }
}

/// Prompt body for `POST /v1/agents/:id/tasks`. Accepts `goal` (the task
/// vocabulary) or `prompt` (the agent vocabulary); the rest mirrors
/// [`crate::CreateTask`] and is layered over the agent's own configuration.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct CreateAgentTaskRequest {
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub apply: bool,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub verify_command: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

// ---------------------------------------------------------------------------
// Errors.
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) enum AgentError {
    Invalid(String),
    NotFound,
    Conflict {
        code: &'static str,
        message: String,
    },
    LimitExceeded(String),
    /// Carries the detail for the server log; clients get a generic 500.
    Persist(String),
}

impl AgentError {
    fn status(&self) -> StatusCode {
        match self {
            AgentError::Invalid(_) => StatusCode::BAD_REQUEST,
            AgentError::NotFound => StatusCode::NOT_FOUND,
            AgentError::Conflict { .. } => StatusCode::CONFLICT,
            AgentError::LimitExceeded(_) => StatusCode::TOO_MANY_REQUESTS,
            AgentError::Persist(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn code(&self) -> &'static str {
        match self {
            AgentError::Invalid(_) => "invalid_request",
            AgentError::NotFound => "agent_not_found",
            AgentError::Conflict { code, .. } => code,
            AgentError::LimitExceeded(_) => "limit_exceeded",
            AgentError::Persist(_) => "internal",
        }
    }

    fn message(&self) -> String {
        match self {
            AgentError::Invalid(message) => message.clone(),
            AgentError::NotFound => "agent not found".to_string(),
            AgentError::Conflict { message, .. } => message.clone(),
            AgentError::LimitExceeded(message) => message.clone(),
            AgentError::Persist(_) => "agent store unavailable".to_string(),
        }
    }

    fn into_response(self, config: &Config) -> Response {
        if let AgentError::Persist(detail) = &self {
            tracing::warn!(error = %detail, "agent store persistence failed");
        }
        json_error(self.status(), self.code(), &config.redact(&self.message()))
    }
}

// ---------------------------------------------------------------------------
// Validation helpers.
// ---------------------------------------------------------------------------

fn check_text(
    value: &str,
    field: &str,
    max_chars: usize,
    multiline: bool,
) -> Result<(), AgentError> {
    if value.chars().count() > max_chars {
        return Err(AgentError::Invalid(format!(
            "{field} exceeds the maximum length of {max_chars} characters"
        )));
    }
    let has_control = value
        .chars()
        .any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\r' | '\t')));
    if has_control {
        return Err(AgentError::Invalid(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

fn cleaned_status(raw: &str) -> Result<String, AgentError> {
    let status = raw.trim().to_ascii_lowercase();
    if status.is_empty() {
        return Ok(STATUS_ACTIVE.to_string());
    }
    match status.as_str() {
        STATUS_ACTIVE | STATUS_DISABLED | STATUS_ARCHIVED => Ok(status),
        _ => Err(AgentError::Invalid(
            "status must be active, disabled or archived".to_string(),
        )),
    }
}

fn cleaned_parent(raw: Option<String>) -> Option<String> {
    raw.map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn validate_profile(profile: &AgentProfile) -> Result<(), AgentError> {
    if profile.name.trim().is_empty() {
        return Err(AgentError::Invalid("name must be non-empty".to_string()));
    }
    check_text(&profile.name, "name", MAX_NAME_CHARS, false)?;
    check_text(
        &profile.description,
        "description",
        MAX_DESCRIPTION_CHARS,
        true,
    )?;
    check_text(&profile.provider, "provider", MAX_PROVIDER_CHARS, false)?;
    check_text(&profile.model, "model", MAX_MODEL_CHARS, false)?;
    check_text(
        &profile.system_prompt,
        "system_prompt",
        MAX_SYSTEM_PROMPT_CHARS,
        true,
    )?;
    check_text(&profile.cwd, "cwd", MAX_CWD_CHARS, false)?;
    match profile.status.as_str() {
        STATUS_ACTIVE | STATUS_DISABLED | STATUS_ARCHIVED => {}
        _ => {
            return Err(AgentError::Invalid(
                "status must be active, disabled or archived".to_string(),
            ))
        }
    }
    if let Some(parent_id) = &profile.parent_id {
        if parent_id.trim().is_empty() {
            return Err(AgentError::Invalid(
                "parent_id must be non-empty".to_string(),
            ));
        }
        check_text(parent_id, "parent_id", MAX_ID_CHARS, false)?;
    }
    Ok(())
}

fn would_cycle(agents: &[AgentProfile], agent_id: &str, new_parent: &str) -> bool {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut current: Option<&str> = Some(new_parent);
    while let Some(id) = current {
        if id == agent_id {
            return true;
        }
        if !seen.insert(id) {
            // A pre-existing cycle in stored data: refuse to extend it.
            return true;
        }
        current = agents
            .iter()
            .find(|agent| agent.id == id)
            .and_then(|agent| agent.parent_id.as_deref());
    }
    false
}

// ---------------------------------------------------------------------------
// Store.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct AgentTaskLink {
    agent_id: String,
    task_id: String,
    created_at_ms: i64,
}

#[derive(Debug, Clone)]
struct StoredState {
    agents: Vec<AgentProfile>,
    task_links: Vec<AgentTaskLink>,
}

impl Default for StoredState {
    fn default() -> Self {
        Self {
            agents: Vec::new(),
            task_links: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedAgents {
    version: u32,
    #[serde(default)]
    agents: Vec<AgentProfile>,
    #[serde(default)]
    task_links: Vec<AgentTaskLink>,
}

pub(crate) struct AgentStore {
    path: PathBuf,
    max_agents: usize,
    state: Mutex<StoredState>,
}

impl AgentStore {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self::with_max_agents(data_dir, MAX_AGENTS)
    }

    pub(crate) fn with_max_agents(data_dir: &Path, max_agents: usize) -> Self {
        let path = data_dir.join(AGENTS_FILE);
        let state = load_state(&path);
        Self {
            path,
            max_agents: max_agents.max(1),
            state: Mutex::new(state),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StoredState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn list(&self) -> Vec<AgentProfile> {
        let mut agents = self.lock().agents.clone();
        agents.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        agents
    }

    pub(crate) fn get(&self, id: &str) -> Option<AgentProfile> {
        self.lock()
            .agents
            .iter()
            .find(|agent| agent.id == id)
            .cloned()
    }

    pub(crate) fn create(&self, draft: AgentDraft, at_ms: i64) -> Result<AgentProfile, AgentError> {
        let profile = AgentProfile {
            id: format!("agent-{}", Uuid::new_v4()),
            name: draft.name.trim().to_string(),
            description: draft.description.trim().to_string(),
            provider: draft.provider.trim().to_string(),
            model: draft.model.trim().to_string(),
            system_prompt: draft.system_prompt.trim().to_string(),
            cwd: draft.cwd.trim().to_string(),
            parent_id: cleaned_parent(draft.parent_id),
            created_at_ms: at_ms,
            updated_at_ms: at_ms,
            status: cleaned_status(&draft.status)?,
        };
        validate_profile(&profile)?;

        let mut guard = self.lock();
        if guard.agents.len() >= self.max_agents {
            return Err(AgentError::LimitExceeded(format!(
                "agent limit exceeded (max {} agents)",
                self.max_agents
            )));
        }
        if let Some(parent_id) = &profile.parent_id {
            if !guard.agents.iter().any(|agent| &agent.id == parent_id) {
                return Err(AgentError::Invalid(
                    "parent_id does not reference an existing agent".to_string(),
                ));
            }
        }
        let mut next = guard.clone();
        next.agents.push(profile.clone());
        persist_state(&self.path, &next)?;
        *guard = next;
        Ok(profile)
    }

    pub(crate) fn update(
        &self,
        id: &str,
        patch: AgentPatch,
        at_ms: i64,
    ) -> Result<AgentProfile, AgentError> {
        let mut guard = self.lock();
        let Some(index) = guard.agents.iter().position(|agent| agent.id == id) else {
            return Err(AgentError::NotFound);
        };
        if patch.is_empty() {
            return Ok(guard.agents[index].clone());
        }
        let mut updated = guard.agents[index].clone();
        if let Some(value) = patch.name {
            updated.name = value.trim().to_string();
        }
        if let Some(value) = patch.description {
            updated.description = value.trim().to_string();
        }
        if let Some(value) = patch.provider {
            updated.provider = value.trim().to_string();
        }
        if let Some(value) = patch.model {
            updated.model = value.trim().to_string();
        }
        if let Some(value) = patch.system_prompt {
            updated.system_prompt = value.trim().to_string();
        }
        if let Some(value) = patch.cwd {
            updated.cwd = value.trim().to_string();
        }
        if let Some(parent_id) = patch.parent_id {
            updated.parent_id = cleaned_parent(parent_id);
        }
        if let Some(value) = patch.status {
            updated.status = cleaned_status(&value)?;
        }
        validate_profile(&updated)?;

        if let Some(parent_id) = &updated.parent_id {
            if parent_id == id {
                return Err(AgentError::Invalid(
                    "agent cannot be its own parent".to_string(),
                ));
            }
            if !guard.agents.iter().any(|agent| &agent.id == parent_id) {
                return Err(AgentError::Invalid(
                    "parent_id does not reference an existing agent".to_string(),
                ));
            }
            if would_cycle(&guard.agents, id, parent_id) {
                return Err(AgentError::Conflict {
                    code: "agent_parent_cycle",
                    message: "parent_id would create a cycle".to_string(),
                });
            }
        }

        updated.updated_at_ms = at_ms.max(updated.created_at_ms);
        let mut next = guard.clone();
        next.agents[index] = updated.clone();
        persist_state(&self.path, &next)?;
        *guard = next;
        Ok(updated)
    }

    pub(crate) fn delete(&self, id: &str) -> Result<AgentProfile, AgentError> {
        let mut guard = self.lock();
        let Some(index) = guard.agents.iter().position(|agent| agent.id == id) else {
            return Err(AgentError::NotFound);
        };
        if guard
            .agents
            .iter()
            .any(|agent| agent.parent_id.as_deref() == Some(id))
        {
            return Err(AgentError::Conflict {
                code: "agent_has_children",
                message: "agent still has child agents; reparent or delete them first".to_string(),
            });
        }
        let mut next = guard.clone();
        let removed = next.agents.remove(index);
        next.task_links.retain(|link| link.agent_id != id);
        persist_state(&self.path, &next)?;
        *guard = next;
        Ok(removed)
    }

    /// Record that `task_id` was created for `agent_id`. Returns `false`
    /// when the link already existed (an idempotent replay).
    pub(crate) fn link_task(
        &self,
        agent_id: &str,
        task_id: &str,
        at_ms: i64,
    ) -> Result<bool, AgentError> {
        let mut guard = self.lock();
        if !guard.agents.iter().any(|agent| agent.id == agent_id) {
            return Err(AgentError::NotFound);
        }
        if guard
            .task_links
            .iter()
            .any(|link| link.agent_id == agent_id && link.task_id == task_id)
        {
            return Ok(false);
        }
        let mut next = guard.clone();
        next.task_links.push(AgentTaskLink {
            agent_id: agent_id.to_string(),
            task_id: task_id.to_string(),
            created_at_ms: at_ms,
        });
        enforce_link_cap(&mut next.task_links, agent_id);
        persist_state(&self.path, &next)?;
        *guard = next;
        Ok(true)
    }

    pub(crate) fn task_ids_for(&self, agent_id: &str) -> Vec<String> {
        self.lock()
            .task_links
            .iter()
            .filter(|link| link.agent_id == agent_id)
            .map(|link| link.task_id.clone())
            .collect()
    }
}

fn enforce_link_cap(links: &mut Vec<AgentTaskLink>, agent_id: &str) {
    loop {
        let count = links
            .iter()
            .filter(|link| link.agent_id == agent_id)
            .count();
        if count <= MAX_TASK_LINKS_PER_AGENT {
            return;
        }
        let Some(position) = links.iter().position(|link| link.agent_id == agent_id) else {
            return;
        };
        links.remove(position);
    }
}

fn persist_state(path: &Path, state: &StoredState) -> Result<(), AgentError> {
    let payload = PersistedAgents {
        version: AGENTS_FILE_VERSION,
        agents: state.agents.clone(),
        task_links: state.task_links.clone(),
    };
    let raw = serde_json::to_string_pretty(&payload)
        .map_err(|error| AgentError::Persist(format!("agent store encode: {error}")))?;
    crate::production::write_private_file(path, raw.as_bytes()).map_err(|error| {
        AgentError::Persist(format!("agent store write {}: {error}", path.display()))
    })
}

fn quarantine(path: &Path, extension: String) {
    let aside = path.with_extension(extension);
    if let Err(error) = std::fs::rename(path, &aside) {
        tracing::warn!(%error, "could not quarantine agent store");
    }
}

fn load_state(path: &Path) -> StoredState {
    let empty = StoredState::default();
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > MAX_AGENTS_FILE_BYTES {
            tracing::warn!("ignoring oversized agent store at {}", path.display());
            quarantine(path, "json.corrupt".to_string());
            return empty;
        }
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return empty;
    };
    let persisted: PersistedAgents = match serde_json::from_str(&text) {
        Ok(parsed) => parsed,
        Err(error) => {
            tracing::warn!(%error, "ignoring unreadable agent store");
            quarantine(path, "json.corrupt".to_string());
            return empty;
        }
    };
    if persisted.version != AGENTS_FILE_VERSION {
        tracing::warn!(
            version = persisted.version,
            "agent store version is not supported"
        );
        quarantine(path, format!("json.v{}.unsupported", persisted.version));
        return empty;
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut agents: Vec<AgentProfile> = Vec::new();
    for mut agent in persisted.agents {
        agent.id = agent.id.trim().to_string();
        agent.name = agent.name.trim().to_string();
        agent.provider = agent.provider.trim().to_string();
        agent.model = agent.model.trim().to_string();
        agent.cwd = agent.cwd.trim().to_string();
        agent.status = agent.status.trim().to_ascii_lowercase();
        if agent.status.is_empty() {
            agent.status = STATUS_ACTIVE.to_string();
        }
        agent.parent_id = cleaned_parent(agent.parent_id);
        if agent.id.is_empty()
            || agent.id.chars().count() > MAX_ID_CHARS
            || !seen.insert(agent.id.clone())
            || validate_profile(&agent).is_err()
        {
            tracing::warn!(id = %agent.id, "ignoring invalid persisted agent");
            continue;
        }
        agents.push(agent);
    }
    let ids: HashSet<String> = agents.iter().map(|agent| agent.id.clone()).collect();
    for agent in &mut agents {
        if let Some(parent_id) = &agent.parent_id {
            if parent_id == &agent.id || !ids.contains(parent_id) {
                tracing::warn!(id = %agent.id, "persisted agent parent is missing; clearing it");
                agent.parent_id = None;
            }
        }
    }

    let mut links: Vec<AgentTaskLink> = Vec::new();
    let mut seen_links: HashSet<(String, String)> = HashSet::new();
    for link in persisted.task_links {
        if !ids.contains(&link.agent_id)
            || link.task_id.trim().is_empty()
            || link.task_id.chars().count() > 256
            || !seen_links.insert((link.agent_id.clone(), link.task_id.clone()))
        {
            continue;
        }
        links.push(link);
    }
    // Keep only the newest links per agent.
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut kept: Vec<AgentTaskLink> = Vec::new();
    for link in links.into_iter().rev() {
        let count = counts.entry(link.agent_id.clone()).or_insert(0);
        if *count < MAX_TASK_LINKS_PER_AGENT {
            *count += 1;
            kept.push(link);
        }
    }
    kept.reverse();

    StoredState {
        agents,
        task_links: kept,
    }
}

// ---------------------------------------------------------------------------
// HTTP handlers. Every route requires the owner bearer token (header only;
// query tokens stay scoped to the SSE routes, as everywhere else).
// ---------------------------------------------------------------------------

fn normalize_cwd(raw: &str, state: &AppState) -> Result<String, AgentError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    check_text(raw, "cwd", MAX_CWD_CHARS, false)?;
    let canonical = Path::new(raw)
        .canonicalize()
        .map_err(|_| AgentError::Invalid(format!("cwd is not an existing directory: {raw}")))?;
    if !canonical.is_dir() {
        return Err(AgentError::Invalid(format!(
            "cwd is not an existing directory: {raw}"
        )));
    }
    if !crate::production::dir_within_allowed(&canonical, &state.config.prod.allowed_dirs) {
        return Err(AgentError::Invalid(
            "cwd is outside the allowed directories".to_string(),
        ));
    }
    Ok(display_path(&canonical))
}

fn draft_from_create(request: CreateAgent, state: &AppState) -> Result<AgentDraft, AgentError> {
    let name = request
        .name
        .ok_or_else(|| AgentError::Invalid("name is required".to_string()))?;
    let cwd = match request.cwd {
        Some(raw) => normalize_cwd(&raw, state)?,
        None => String::new(),
    };
    Ok(AgentDraft {
        name,
        description: request.description.unwrap_or_default(),
        provider: request.provider.unwrap_or_default(),
        model: request.model.unwrap_or_default(),
        system_prompt: request.system_prompt.unwrap_or_default(),
        cwd,
        parent_id: request.parent_id,
        status: request.status.unwrap_or_default(),
    })
}

fn patch_from_update(request: UpdateAgent, state: &AppState) -> Result<AgentPatch, AgentError> {
    let cwd = match &request.cwd {
        Some(raw) => Some(normalize_cwd(raw, state)?),
        None => None,
    };
    let parent_id = request.parent_id.map(cleaned_parent);
    Ok(AgentPatch {
        name: request.name,
        description: request.description,
        provider: request.provider,
        model: request.model,
        system_prompt: request.system_prompt,
        cwd,
        parent_id,
        status: request.status,
    })
}

pub(crate) async fn list_agent_profiles(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if !authorized_header_cfg(&headers, &state.config) {
        return unauthorized();
    }
    let agents = state.agents.list();
    let count = agents.len();
    Json(json!({
        "agents": agents,
        "count": count,
        "roster": haru_orchestrator::roster_info(),
    }))
    .into_response()
}

pub(crate) async fn create_agent_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateAgent>,
) -> Response {
    if !authorized_header_cfg(&headers, &state.config) {
        return unauthorized();
    }
    let draft = match draft_from_create(request, &state) {
        Ok(draft) => draft,
        Err(error) => return error.into_response(&state.config),
    };
    match state.agents.create(draft, now_ms()) {
        Ok(profile) => (StatusCode::CREATED, Json(profile)).into_response(),
        Err(error) => error.into_response(&state.config),
    }
}

pub(crate) async fn get_agent_profile(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !authorized_header_cfg(&headers, &state.config) {
        return unauthorized();
    }
    match state.agents.get(&id) {
        Some(profile) => Json(profile).into_response(),
        None => AgentError::NotFound.into_response(&state.config),
    }
}

pub(crate) async fn update_agent_profile(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(request): Json<UpdateAgent>,
) -> Response {
    if !authorized_header_cfg(&headers, &state.config) {
        return unauthorized();
    }
    let patch = match patch_from_update(request, &state) {
        Ok(patch) => patch,
        Err(error) => return error.into_response(&state.config),
    };
    match state.agents.update(&id, patch, now_ms()) {
        Ok(profile) => Json(profile).into_response(),
        Err(error) => error.into_response(&state.config),
    }
}

pub(crate) async fn delete_agent_profile(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !authorized_header_cfg(&headers, &state.config) {
        return unauthorized();
    }
    match state.agents.delete(&id) {
        Ok(_) => Json(json!({ "deleted": true, "id": id })).into_response(),
        Err(error) => error.into_response(&state.config),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct AgentTasksQuery {
    #[serde(default)]
    limit: Option<usize>,
}

pub(crate) async fn list_agent_tasks(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<AgentTasksQuery>,
    headers: HeaderMap,
) -> Response {
    if !authorized_header_cfg(&headers, &state.config) {
        return unauthorized();
    }
    if state.agents.get(&id).is_none() {
        return AgentError::NotFound.into_response(&state.config);
    }
    let limit = query.limit.unwrap_or(MAX_TASK_LINKS_PER_AGENT);
    if limit == 0 || limit > MAX_TASK_LINKS_PER_AGENT {
        return AgentError::Invalid(format!(
            "limit must be between 1 and {MAX_TASK_LINKS_PER_AGENT}"
        ))
        .into_response(&state.config);
    }
    let wanted: HashSet<String> = state.agents.task_ids_for(&id).into_iter().collect();
    let mut views: Vec<crate::TaskView> = {
        let store = lock_tasks(&state.tasks);
        store
            .values()
            .filter(|task| wanted.contains(&task.view.id))
            .map(|task| task.view.clone())
            .collect()
    };
    views.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    views.truncate(limit);
    let count = views.len();
    Json(json!({
        "agent_id": id,
        "count": count,
        "tasks": views,
    }))
    .into_response()
}

fn agent_goal(agent: &AgentProfile, prompt: &str) -> String {
    let mut goal = format!("## Agent: {}\n", agent.name);
    if !agent.description.trim().is_empty() {
        goal.push_str(&format!("{}\n", agent.description.trim()));
    }
    if !agent.system_prompt.trim().is_empty() {
        goal.push_str(&format!(
            "\n## Agent instructions\n{}\n",
            agent.system_prompt.trim()
        ));
    }
    goal.push_str(&format!("\n## Prompt\n{}", prompt.trim()));
    goal
}

/// Create a task for an agent through the existing task-creation path.
/// The agent contributes its model selector, working directory and
/// instructions (as a goal preamble); request fields override them.
pub(crate) async fn create_agent_task(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    peer: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(request): Json<CreateAgentTaskRequest>,
) -> Response {
    if !authorized_header_cfg(&headers, &state.config) {
        return unauthorized();
    }
    let Some(agent) = state.agents.get(&id) else {
        return AgentError::NotFound.into_response(&state.config);
    };
    if agent.status != STATUS_ACTIVE {
        return json_error(
            StatusCode::CONFLICT,
            "agent_disabled",
            "agent is not active",
        );
    }
    let prompt = request
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            request
                .goal
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
        })
        .map(str::to_string);
    let Some(prompt) = prompt else {
        return AgentError::Invalid("goal (or prompt) is required".to_string())
            .into_response(&state.config);
    };
    if prompt.chars().count() > crate::production::MAX_GOAL_CHARS {
        return AgentError::Invalid("goal exceeds the maximum length".to_string())
            .into_response(&state.config);
    }
    let dir = request
        .dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| agent.cwd.clone());
    if dir.trim().is_empty() {
        return AgentError::Invalid(
            "dir is required: the prompt did not supply dir and the agent has no cwd".to_string(),
        )
        .into_response(&state.config);
    }
    let model = request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let own = agent.model.trim();
            if own.is_empty() {
                None
            } else {
                Some(own.to_string())
            }
        });

    let task_request = CreateTask {
        kind: request.kind.unwrap_or_default(),
        goal: agent_goal(&agent, &prompt),
        dir,
        apply: request.apply,
        max_turns: request.max_turns,
        timeout_ms: request.timeout_ms,
        model,
        verify_command: request.verify_command,
        idempotency_key: request.idempotency_key,
    };

    // Reuse the one task-creation path: admission, idempotency, the active
    // cap, persistence and the spawned runner all stay in `create_task`.
    let downstream =
        crate::create_task(State(state.clone()), peer, headers, Json(task_request)).await;
    let status = downstream.status();
    let (parts, body) = downstream.into_parts();
    let bytes = axum::body::to_bytes(body, 1024 * 1024)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let Some(task_id) = value.get("id").and_then(Value::as_str).map(str::to_string) else {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    let linked = match state.agents.link_task(&agent.id, &task_id, now_ms()) {
        Ok(linked) => linked,
        Err(error) => {
            // The task exists and is running; a failed link must not turn a
            // successful creation into an error the client would retry.
            tracing::warn!(agent_id = %agent.id, task_id = %task_id, error = ?error, "agent task link failed");
            false
        }
    };
    let replayed = value
        .get("replayed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    (
        status,
        Json(json!({
            "id": task_id.clone(),
            "task_id": task_id,
            "agent_id": agent.id.clone(),
            "linked": linked,
            "replayed": replayed,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::production;
    use std::sync::Arc;
    use std::time::Duration;

    const TOKEN: &str = "test-token-at-least-16-chars";

    fn temp_data_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("haru-agents-{name}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp data dir");
        dir
    }

    fn sample_draft(name: &str) -> AgentDraft {
        AgentDraft {
            name: name.to_string(),
            description: "reviews changes".to_string(),
            provider: "test".to_string(),
            model: "test-model".to_string(),
            system_prompt: "Cite file paths.".to_string(),
            cwd: String::new(),
            parent_id: None,
            status: STATUS_ACTIVE.to_string(),
        }
    }

    #[test]
    fn store_crud_persists_across_restart_and_guards_children() {
        let dir = temp_data_dir("crud");
        let store = AgentStore::new(&dir);
        let parent = store.create(sample_draft("parent"), 1_000).unwrap();
        assert!(parent.id.starts_with("agent-"));
        assert_eq!(parent.created_at_ms, 1_000);

        let mut child_draft = sample_draft("child");
        child_draft.parent_id = Some(parent.id.clone());
        let child = store.create(child_draft, 2_000).unwrap();
        assert_eq!(child.parent_id.as_deref(), Some(parent.id.as_str()));

        // A parent with children cannot be deleted.
        let err = store.delete(&parent.id).unwrap_err();
        assert!(matches!(
            err,
            AgentError::Conflict {
                code: "agent_has_children",
                ..
            }
        ));

        let updated = store
            .update(
                &child.id,
                AgentPatch {
                    name: Some("renamed".to_string()),
                    status: Some("disabled".to_string()),
                    parent_id: Some(None),
                    ..Default::default()
                },
                3_000,
            )
            .unwrap();
        assert_eq!(updated.name, "renamed");
        assert_eq!(updated.status, "disabled");
        assert_eq!(updated.parent_id, None);
        assert_eq!(updated.updated_at_ms, 3_000);

        // Task links survive too, de-duplicated.
        assert!(store.link_task(&child.id, "task-1", 3_100).unwrap());
        assert!(!store.link_task(&child.id, "task-1", 3_200).unwrap());

        // Restart recovery: a fresh store over the same data dir sees all.
        let reopened = AgentStore::new(&dir);
        assert_eq!(reopened.list().len(), 2);
        let restored = reopened.get(&child.id).expect("child restored");
        assert_eq!(restored.name, "renamed");
        assert_eq!(reopened.task_ids_for(&child.id), vec!["task-1".to_string()]);

        reopened.delete(&child.id).unwrap();
        reopened.delete(&parent.id).unwrap();
        assert!(AgentStore::new(&dir).list().is_empty());
        assert!(matches!(reopened.get(&parent.id), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parent_cycles_self_parents_and_missing_parents_are_rejected() {
        let dir = temp_data_dir("parent");
        let store = AgentStore::new(&dir);
        let a = store.create(sample_draft("a"), 1).unwrap();

        let mut orphan = sample_draft("orphan");
        orphan.parent_id = Some("agent-missing".to_string());
        assert!(matches!(
            store.create(orphan, 2),
            Err(AgentError::Invalid(_))
        ));

        let mut b_draft = sample_draft("b");
        b_draft.parent_id = Some(a.id.clone());
        let b = store.create(b_draft, 3).unwrap();

        // b -> a, so a -> b would close a cycle.
        let cycle = store.update(
            &a.id,
            AgentPatch {
                parent_id: Some(Some(b.id.clone())),
                ..Default::default()
            },
            4,
        );
        assert!(matches!(
            cycle,
            Err(AgentError::Conflict {
                code: "agent_parent_cycle",
                ..
            })
        ));

        let self_parent = store.update(
            &a.id,
            AgentPatch {
                parent_id: Some(Some(a.id.clone())),
                ..Default::default()
            },
            5,
        );
        assert!(matches!(self_parent, Err(AgentError::Invalid(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_bounds_reject_oversized_fields_bad_status_and_extra_agents() {
        let dir = temp_data_dir("bounds");
        let store = AgentStore::with_max_agents(&dir, 2);

        let mut empty_name = sample_draft("   ");
        assert!(matches!(
            store.create(empty_name.clone(), 1),
            Err(AgentError::Invalid(_))
        ));
        empty_name.name = "x".repeat(MAX_NAME_CHARS + 1);
        assert!(matches!(
            store.create(empty_name.clone(), 1),
            Err(AgentError::Invalid(_))
        ));
        let mut long_prompt = sample_draft("long");
        long_prompt.system_prompt = "x".repeat(MAX_SYSTEM_PROMPT_CHARS + 1);
        assert!(matches!(
            store.create(long_prompt, 1),
            Err(AgentError::Invalid(_))
        ));
        let mut bad_status = sample_draft("badstatus");
        bad_status.status = "sleeping".to_string();
        assert!(matches!(
            store.create(bad_status, 1),
            Err(AgentError::Invalid(_))
        ));

        store.create(sample_draft("one"), 1).unwrap();
        store.create(sample_draft("two"), 2).unwrap();
        let err = store.create(sample_draft("three"), 3).unwrap_err();
        assert!(matches!(err, AgentError::LimitExceeded(_)));
        assert_eq!(err.code(), "limit_exceeded");
        assert_eq!(store.list().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn patch_parent_null_is_distinct_from_absent() {
        let absent: UpdateAgent = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.parent_id, None);
        let cleared: UpdateAgent = serde_json::from_str(r#"{"parent_id":null}"#).unwrap();
        assert_eq!(cleared.parent_id, Some(None));
        let set: UpdateAgent = serde_json::from_str(r#"{"parent_id":"agent-1"}"#).unwrap();
        assert_eq!(set.parent_id, Some(Some("agent-1".to_string())));
    }

    #[test]
    fn corrupt_store_is_quarantined_not_overwritten() {
        let dir = temp_data_dir("corrupt");
        std::fs::write(dir.join(AGENTS_FILE), "{not json").unwrap();
        let store = AgentStore::new(&dir);
        assert!(store.list().is_empty());
        assert!(dir.join("agents.json.corrupt").exists());
        assert!(!dir.join(AGENTS_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- HTTP harness, mirroring the main.rs test rig. -------------------

    fn test_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("haru-agents-http-{tag}-{}", Uuid::new_v4()));
        for sub in ["data", "out", "project"] {
            std::fs::create_dir_all(root.join(sub)).expect("temp subdir");
        }
        root
    }

    fn test_state(root: &Path, prod: production::ProdSettings) -> AppState {
        let catalog = haru_gateway::ModelCatalog::single(haru_gateway::ModelSpec {
            id: "test-model".to_string(),
            provider: "test".to_string(),
            model: "test-model".to_string(),
            // Port 1 refuses fast: spawned tasks fail quickly.
            endpoint: "http://127.0.0.1:1/v1".to_string(),
            api_key_env: None,
            tier: haru_gateway::ModelTier::Fast,
            capabilities: vec![
                haru_gateway::Capability::Chat,
                haru_gateway::Capability::Tools,
            ],
            context_window: 128_000,
            input_cost_per_mtok: 0.0,
            output_cost_per_mtok: 0.0,
        });
        let data_dir = root.join("data");
        let provider_timeout_secs = prod.provider_timeout_secs;
        let config = Arc::new(Config {
            token: TOKEN.to_string(),
            admin_token: None,
            api_key: "test-provider-key".to_string(),
            model: "test-model".to_string(),
            models: Arc::new(crate::models::ModelRegistry::new(catalog, &data_dir)),
            profile: Arc::new(crate::profile::ProfileStore::new(&data_dir)),
            data_dir,
            out_dir: root.join("out"),
            prod,
            http_client: production::http_client(provider_timeout_secs),
        });
        AppState::new(config)
    }

    fn test_prod(root: &Path) -> production::ProdSettings {
        let mut prod = production::ProdSettings::standalone_default();
        prod.rate_limit_per_min = 0;
        prod.max_active_tasks = 10;
        prod.allowed_dirs = vec![root
            .join("project")
            .canonicalize()
            .expect("project canonical")];
        prod
    }

    async fn spawn_test_server(state: AppState) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("local addr");
        let app = crate::build_router(state).into_make_service_with_connect_info::<SocketAddr>();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), handle)
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("client")
    }

    async fn create_agent(
        client: &reqwest::Client,
        base: &str,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let resp = client
            .post(format!("{base}/v1/agents"))
            .bearer_auth(TOKEN)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let value: serde_json::Value = resp.json().await.unwrap_or_default();
        (status, value)
    }

    #[tokio::test]
    async fn http_crud_auth_bounds_parenting_and_persistence() {
        let root = test_root("crud");
        let project = root.join("project");
        let project_str = project.to_string_lossy().to_string();
        let state = test_state(&root, test_prod(&root));
        let (base, server) = spawn_test_server(state).await;
        let client = test_client();

        // Every agent route rejects missing/wrong auth before doing work.
        let unauth_cases: Vec<(reqwest::Method, String, Option<serde_json::Value>)> = vec![
            (reqwest::Method::GET, "/v1/agents".to_string(), None),
            (
                reqwest::Method::POST,
                "/v1/agents".to_string(),
                Some(json!({ "name": "x" })),
            ),
            (reqwest::Method::GET, "/v1/agents/agent-x".to_string(), None),
            (
                reqwest::Method::PATCH,
                "/v1/agents/agent-x".to_string(),
                Some(json!({ "name": "y" })),
            ),
            (
                reqwest::Method::DELETE,
                "/v1/agents/agent-x".to_string(),
                None,
            ),
            (
                reqwest::Method::GET,
                "/v1/agents/agent-x/tasks".to_string(),
                None,
            ),
            (
                reqwest::Method::POST,
                "/v1/agents/agent-x/tasks".to_string(),
                Some(json!({ "prompt": "hi", "dir": project_str })),
            ),
        ];
        for (method, path, body) in unauth_cases {
            let mut req = client.request(method.clone(), format!("{base}{path}"));
            if let Some(body) = &body {
                req = req.json(body);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(
                resp.status().as_u16(),
                401,
                "{method} {path} must require auth"
            );
        }
        let wrong = client
            .get(format!("{base}/v1/agents"))
            .bearer_auth("wrong-token-value-1234")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status().as_u16(), 401);
        let query_only = client
            .get(format!("{base}/v1/agents?token={TOKEN}"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            query_only.status().as_u16(),
            401,
            "query tokens are SSE-only"
        );

        // Create parent + child.
        let (status, parent) = create_agent(
            &client,
            &base,
            json!({
                "name": "lead", "description": "parent", "provider": "test",
                "model": "test-model", "system_prompt": "Be precise.",
                "cwd": project_str,
            }),
        )
        .await;
        assert_eq!(status, 201, "parent create: {parent}");
        assert_eq!(parent["status"], "active");
        assert_eq!(parent["parent_id"], serde_json::Value::Null);
        let parent_id = parent["id"].as_str().expect("parent id").to_string();

        let (status, child) = create_agent(
            &client,
            &base,
            json!({ "name": "worker", "parent_id": parent_id }),
        )
        .await;
        assert_eq!(status, 201, "child create: {child}");
        let child_id = child["id"].as_str().expect("child id").to_string();
        assert_eq!(child["parent_id"], parent_id);

        let list = client
            .get(format!("{base}/v1/agents"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(list.status().as_u16(), 200);
        let list_body: serde_json::Value = list.json().await.unwrap();
        assert_eq!(list_body["agents"].as_array().unwrap().len(), 2);
        assert_eq!(list_body["roster"].as_array().unwrap().len(), 12);

        // Bounds and validation are clean 400s, not panics or 500s.
        for (body, why) in [
            (json!({ "name": "  " }), "empty name"),
            (json!({}), "missing name"),
            (
                json!({ "name": "x".repeat(MAX_NAME_CHARS + 1) }),
                "oversized name",
            ),
            (
                json!({ "name": "ok", "cwd": root.join("does-not-exist").to_string_lossy().to_string() }),
                "missing cwd",
            ),
            (
                json!({ "name": "ok", "cwd": root.join("out").to_string_lossy().to_string() }),
                "cwd outside allowed dirs",
            ),
            (
                json!({ "name": "ok", "parent_id": "agent-missing" }),
                "missing parent",
            ),
        ] {
            let (status, value) = create_agent(&client, &base, body).await;
            assert_eq!(status, 400, "{why}: {value}");
            assert_eq!(value["code"], "invalid_request", "{why}");
        }

        // Patch: rename/disable child; cycle and missing targets are errors.
        let patch = client
            .patch(format!("{base}/v1/agents/{child_id}"))
            .bearer_auth(TOKEN)
            .json(&json!({ "name": "renamed", "status": "disabled" }))
            .send()
            .await
            .unwrap();
        assert_eq!(patch.status().as_u16(), 200);
        let patched: serde_json::Value = patch.json().await.unwrap();
        assert_eq!(patched["name"], "renamed");
        assert_eq!(patched["status"], "disabled");

        let cycle = client
            .patch(format!("{base}/v1/agents/{parent_id}"))
            .bearer_auth(TOKEN)
            .json(&json!({ "parent_id": child_id }))
            .send()
            .await
            .unwrap();
        assert_eq!(cycle.status().as_u16(), 409);
        let cycle_body: serde_json::Value = cycle.json().await.unwrap();
        assert_eq!(cycle_body["code"], "agent_parent_cycle");

        let missing_patch = client
            .patch(format!("{base}/v1/agents/agent-missing"))
            .bearer_auth(TOKEN)
            .json(&json!({ "name": "x" }))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_patch.status().as_u16(), 404);

        // Delete guards children; clearing the parent releases them.
        let blocked = client
            .delete(format!("{base}/v1/agents/{parent_id}"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status().as_u16(), 409);

        let clear = client
            .patch(format!("{base}/v1/agents/{child_id}"))
            .bearer_auth(TOKEN)
            .json(&json!({ "parent_id": serde_json::Value::Null }))
            .send()
            .await
            .unwrap();
        assert_eq!(clear.status().as_u16(), 200);
        let cleared: serde_json::Value = clear.json().await.unwrap();
        assert_eq!(cleared["parent_id"], serde_json::Value::Null);

        for id in [&child_id, &parent_id] {
            let del = client
                .delete(format!("{base}/v1/agents/{id}"))
                .bearer_auth(TOKEN)
                .send()
                .await
                .unwrap();
            assert_eq!(del.status().as_u16(), 200, "delete {id}");
        }
        let gone = client
            .get(format!("{base}/v1/agents/{parent_id}"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(gone.status().as_u16(), 404);
        server.abort();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn http_registry_survives_restart() {
        let root = test_root("restart");
        let project_str = root.join("project").to_string_lossy().to_string();
        let expected_name = "kept-across-restart".to_string();

        let state = test_state(&root, test_prod(&root));
        let agents = state.agents.clone();
        let (base, server) = spawn_test_server(state).await;
        let client = test_client();
        let (status, parent) = create_agent(
            &client,
            &base,
            json!({ "name": expected_name, "cwd": project_str }),
        )
        .await;
        assert_eq!(status, 201);
        let agent_id = parent["id"].as_str().expect("id").to_string();
        assert_eq!(agents.list().len(), 1);
        server.abort();

        // Restart: a new store over the same data dir recovers the registry.
        let state2 = test_state(&root, test_prod(&root));
        let (base2, server2) = spawn_test_server(state2).await;
        let got = client
            .get(format!("{base2}/v1/agents/{agent_id}"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(got.status().as_u16(), 200);
        let body: serde_json::Value = got.json().await.unwrap();
        assert_eq!(body["name"], expected_name);
        server2.abort();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn http_prompt_reuses_task_creation_and_lists_per_agent() {
        let root = test_root("prompt");
        let project_str = root.join("project").to_string_lossy().to_string();
        let state = test_state(&root, test_prod(&root));
        let (base, server) = spawn_test_server(state).await;
        let client = test_client();

        let (status, agent) = create_agent(
            &client,
            &base,
            json!({
                "name": "reviewer", "provider": "test", "model": "test-model",
                "system_prompt": "Always cite file paths.",
                "cwd": project_str,
            }),
        )
        .await;
        assert_eq!(status, 201, "{agent}");
        let agent_id = agent["id"].as_str().expect("agent id").to_string();

        let unauth = client
            .post(format!("{base}/v1/agents/{agent_id}/tasks"))
            .json(&json!({ "prompt": "review it" }))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status().as_u16(), 401);

        let created = client
            .post(format!("{base}/v1/agents/{agent_id}/tasks"))
            .bearer_auth(TOKEN)
            .json(&json!({ "prompt": "review the change", "kind": "pr" }))
            .send()
            .await
            .unwrap();
        assert_eq!(created.status().as_u16(), 202);
        let created_body: serde_json::Value = created.json().await.unwrap();
        let task_id = created_body["task_id"]
            .as_str()
            .expect("task id")
            .to_string();
        assert_eq!(created_body["agent_id"], agent_id);
        assert_eq!(created_body["linked"], true);

        // The task exists in the shared task store, with the agent config
        // applied as its goal preamble.
        let task = client
            .get(format!("{base}/v1/tasks/{task_id}"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(task.status().as_u16(), 200);
        let task_body: serde_json::Value = task.json().await.unwrap();
        let goal = task_body["goal"].as_str().expect("goal");
        assert!(goal.contains("Always cite file paths."), "goal: {goal}");
        assert!(goal.contains("review the change"), "goal: {goal}");

        // Per-agent listing finds exactly this task; poll briefly in case
        // the spawned run has not settled (its view is present either way).
        let mut found = false;
        for _ in 0..50 {
            let list = client
                .get(format!("{base}/v1/agents/{agent_id}/tasks"))
                .bearer_auth(TOKEN)
                .send()
                .await
                .unwrap();
            assert_eq!(list.status().as_u16(), 200);
            let body: serde_json::Value = list.json().await.unwrap();
            let tasks = body["tasks"].as_array().expect("tasks array").clone();
            if tasks.len() == 1 && tasks[0]["id"] == task_id {
                found = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(found, "agent task listing must contain the created task");

        let missing_tasks = client
            .get(format!("{base}/v1/agents/agent-missing/tasks"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(missing_tasks.status().as_u16(), 404);
        let missing_prompt = client
            .post(format!("{base}/v1/agents/agent-missing/tasks"))
            .bearer_auth(TOKEN)
            .json(&json!({ "prompt": "hi", "dir": project_str }))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_prompt.status().as_u16(), 404);

        // A disabled agent accepts no prompts.
        let (status, disabled) = create_agent(
            &client,
            &base,
            json!({ "name": "off", "status": "disabled", "cwd": project_str }),
        )
        .await;
        assert_eq!(status, 201, "{disabled}");
        let disabled_id = disabled["id"].as_str().expect("disabled id");
        let refused = client
            .post(format!("{base}/v1/agents/{disabled_id}/tasks"))
            .bearer_auth(TOKEN)
            .json(&json!({ "prompt": "hi" }))
            .send()
            .await
            .unwrap();
        assert_eq!(refused.status().as_u16(), 409);

        server.abort();
        let _ = std::fs::remove_dir_all(&root);
    }
}
