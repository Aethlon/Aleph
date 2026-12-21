//! Autonomous Cloud Runtime for Aleph Code.
//!
//! Three additive capabilities built on the existing global database, the
//! encrypted secrets vault, the Crew HTTP client, the Crew bot registry and
//! the harness session launcher:
//!
//! * **Git triggers** — persisted per-repository event rules (`push`, `pr`,
//!   `branch`, `tag`, `any`) with branch patterns. A matching event fires a
//!   local Crew bot when `crew_id` is set, otherwise it starts a normal harness
//!   session in the repository. History is bounded to
//!   [`MAX_GIT_TRIGGER_RUNS`] rows and duplicate fired events are suppressed
//!   inside [`GIT_TRIGGER_DEDUPE_WINDOW_MS`].
//! * **Cloud workers** — a registry of remote `crew` / `haru_server` / `ssh` /
//!   `custom` endpoints. Bearer tokens live only in `crate::secrets_store`
//!   under `cloud_worker_<id>_token`; the worker row stores only that key name
//!   and no command ever returns the token.
//! * **Remote Crew deployment and dispatch** — pushes a local Crew bot profile
//!   to a `crew` worker (public profile fields only: never memory notes, tool
//!   policies, threads, credentials or local paths beyond `cwd`) and sends a
//!   task to it. Dispatch history is bounded to [`MAX_CLOUD_DISPATCHES`] rows.
//!
//! Network calls use `haru_crew::CrewClient` for Crew workers and a small,
//! redirect-free, 10-second, response-capped `/health` probe for
//! `haru_server` / `custom` workers. Errors are scrubbed of any bearer token
//! before they are returned or persisted.

use haru_crew::{CrewAgent, CrewAgentDraft, CrewAgentPatch, CrewClient, CrewError, CrewTaskDraft};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::AppHandle;

use crate::agent::bots::BotProfile;

/// Newest run rows retained for git triggers.
pub const MAX_GIT_TRIGGER_RUNS: usize = 1000;
/// Newest dispatch rows retained for cloud workers.
pub const MAX_CLOUD_DISPATCHES: usize = 1000;
/// Incoming git payloads appended to a trigger prompt are capped at 8 KiB.
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 8 * 1024;
/// Duplicate fired events for the same trigger/event/ref inside this window
/// are recorded as skipped instead of firing twice.
pub const GIT_TRIGGER_DEDUPE_WINDOW_MS: i64 = 3_000;

const MAX_DISPATCH_PROMPT_BYTES: usize = 64 * 1024;
const MAX_HEALTH_BODY_BYTES: usize = 16 * 1024;
const HEALTH_TIMEOUT_SECS: u64 = 10;
const MAX_ERROR_CHARS: usize = 2048;
const HOOK_MARKER: &str = "# HARU-CLOUD-TRIGGER-HOOK v1";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_string()
    } else {
        value.chars().take(max_chars).collect()
    }
}

fn bound_error(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= MAX_ERROR_CHARS {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(MAX_ERROR_CHARS).collect();
        out.push('…');
        out
    }
}

/// Remove a bearer token from any text that may be returned or persisted.
pub fn redact_secret(text: &str, secret: &str) -> String {
    let secret = secret.trim();
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "[redacted]")
    }
}

// -- Schema ------------------------------------------------------------------

/// Lazily create the additive cloud-runtime tables and indexes on the global
/// database. Safe to call on every access; existing rows and tables are kept.
pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS cloud_workers (
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL,
           kind TEXT NOT NULL,
           base_url TEXT NOT NULL,
           auth_secret_key TEXT,
           capabilities_json TEXT NOT NULL DEFAULT '[]',
           status TEXT NOT NULL DEFAULT 'unknown',
           last_seen_ms INTEGER,
           last_error TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS git_triggers (
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL,
           repo_dir TEXT NOT NULL,
           event TEXT NOT NULL DEFAULT 'any',
           branch_pattern TEXT NOT NULL DEFAULT '*',
           prompt TEXT NOT NULL,
           crew_id TEXT,
           team_id TEXT,
           enabled INTEGER NOT NULL DEFAULT 1,
           last_fired_at_ms INTEGER,
           fire_count INTEGER NOT NULL DEFAULT 0,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS git_trigger_runs (
           id TEXT PRIMARY KEY,
           trigger_id TEXT NOT NULL,
           event TEXT NOT NULL,
           ref_name TEXT NOT NULL,
           status TEXT NOT NULL,
           detail TEXT,
           session_id TEXT,
           created_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS cloud_dispatches (
           id TEXT PRIMARY KEY,
           worker_id TEXT NOT NULL,
           kind TEXT NOT NULL,
           bot_id TEXT,
           crew_id TEXT,
           prompt TEXT,
           status TEXT NOT NULL,
           remote_id TEXT,
           error TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_git_triggers_repo
           ON git_triggers (repo_dir, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_git_trigger_runs_trigger_created
           ON git_trigger_runs (trigger_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_git_trigger_runs_created
           ON git_trigger_runs (created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_cloud_dispatches_worker_created
           ON cloud_dispatches (worker_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_cloud_dispatches_created
           ON cloud_dispatches (created_at_ms DESC);",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

// -- Git trigger matching ----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefKind {
    Branch,
    Tag,
    Pr,
    Bare,
}

fn ref_kind(ref_name: &str) -> RefKind {
    let lower = ref_name.trim().to_ascii_lowercase();
    if lower.starts_with("refs/tags/") {
        RefKind::Tag
    } else if lower.starts_with("refs/pull/") || lower.starts_with("refs/merge-requests/") {
        RefKind::Pr
    } else if lower.starts_with("refs/heads/") {
        RefKind::Branch
    } else {
        RefKind::Bare
    }
}

/// Simple glob: `*` matches any sequence of characters (including `/`), every
/// other character is literal. Case-sensitive, matching Git ref semantics.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(star_index) = star {
            pi = star_index + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn split_alternatives(pattern: &str) -> Vec<&str> {
    pattern
        .split(|c| c == ',' || c == '|')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .collect()
}

fn ref_candidates(ref_name: &str) -> Vec<&str> {
    let trimmed = ref_name.trim();
    let mut out = vec![trimmed];
    if let Some(short) = trimmed.strip_prefix("refs/heads/") {
        out.push(short);
    } else if let Some(short) = trimmed.strip_prefix("refs/tags/") {
        out.push(short);
    } else if let Some(rest) = trimmed.strip_prefix("refs/pull/") {
        out.push(rest);
    } else if let Some(rest) = trimmed.strip_prefix("refs/merge-requests/") {
        out.push(rest);
    }
    out
}

/// Match a branch/tag/ref glob against an incoming ref name.
///
/// `pattern` supports an exact name, `*` wildcards (any characters), and
/// comma/`|`-separated alternatives. Empty or `*` matches every non-empty ref.
/// A pattern without `refs/` also matches the short branch/tag name, so
/// `main` matches `refs/heads/main` and `release/*` matches
/// `refs/heads/release/1.0`.
pub fn branch_pattern_matches(pattern: &str, ref_name: &str) -> bool {
    let ref_name = ref_name.trim();
    if ref_name.is_empty() {
        return false;
    }
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern == "*" {
        return true;
    }
    let candidates = ref_candidates(ref_name);
    split_alternatives(pattern).into_iter().any(|token| {
        if token == "*" {
            return true;
        }
        candidates
            .iter()
            .any(|candidate| wildcard_match(token, candidate))
    })
}

fn normalize_event_token(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "push" => Some("push"),
        "pr" | "pull_request" | "pull-request" | "merge_request" | "merge-request" => Some("pr"),
        "branch" => Some("branch"),
        "tag" => Some("tag"),
        "any" => Some("any"),
        _ => None,
    }
}

/// Match an incoming event name against a trigger event selector.
///
/// `selector` supports `any`, `*`, an exact event (`push`, `pr`, `branch`,
/// `tag`) and comma/`|` alternatives (for example `push|tag`). Matching is
/// case-insensitive and accepts `pull_request` as an alias for `pr`.
pub fn event_selector_matches(selector: &str, incoming_event: &str) -> bool {
    let Some(incoming) = normalize_event_token(incoming_event) else {
        return false;
    };
    if incoming == "any" {
        return true;
    }
    let selector = selector.trim();
    if selector.is_empty() {
        return false;
    }
    split_alternatives(selector).into_iter().any(|token| {
        token == "*"
            || token == "any"
            || normalize_event_token(token).map(|value| value == incoming) == Some(true)
    })
}

fn event_token_compatible_with_ref(token: &str, kind: RefKind) -> bool {
    match token {
        "push" => matches!(kind, RefKind::Branch | RefKind::Tag | RefKind::Bare),
        "branch" => matches!(kind, RefKind::Branch | RefKind::Bare),
        "pr" => matches!(kind, RefKind::Pr | RefKind::Branch | RefKind::Bare),
        "tag" => matches!(kind, RefKind::Tag | RefKind::Bare),
        _ => false,
    }
}

/// Pure helper matching a trigger event selector + branch pattern against a
/// ref name.
///
/// `event` is the trigger's event selector (`any`, `*`, an exact `push`/`pr`/
/// `branch`/`tag`, or comma/`|` alternatives). `branch_pattern` supports an
/// exact name, `*` wildcards and comma/`|` alternatives. `ref_name` is the
/// incoming ref (`refs/heads/main`, `refs/tags/v1`, `refs/pull/42/head`, or a
/// short name).
///
/// When the ref carries a recognizable prefix, the event selector is also
/// checked for compatibility (`tag` does not match a branch ref, `branch` does
/// not match a tag ref, and `pr` matches pull refs as well as branch names).
/// The runtime's full trigger matcher additionally checks the incoming event
/// name with [`event_selector_matches`].
pub fn git_event_matches(event: &str, branch_pattern: &str, ref_name: &str) -> bool {
    if !branch_pattern_matches(branch_pattern, ref_name) {
        return false;
    }
    let selector = event.trim();
    if selector.is_empty() {
        return false;
    }
    let kind = ref_kind(ref_name);
    split_alternatives(selector).into_iter().any(|token| {
        token == "*"
            || token == "any"
            || normalize_event_token(token)
                .map(|normalized| event_token_compatible_with_ref(normalized, kind))
                == Some(true)
    })
}

fn normalize_trigger_event(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("any".to_string());
    }
    match normalize_event_token(trimmed) {
        Some(event) => Ok(event.to_string()),
        None => Err(format!(
            "Unknown git trigger event '{trimmed}'. Use push, pr, branch, tag or any."
        )),
    }
}

fn normalize_incoming_event(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "A git trigger event needs an event name (push, pr, branch or tag).".to_string(),
        );
    }
    match normalize_event_token(trimmed) {
        Some(event) if event != "any" => Ok(event.to_string()),
        Some(_) => {
            Err("Incoming git event must be push, pr, branch or tag (not 'any').".to_string())
        }
        None => Err(format!(
            "Unknown incoming git event '{trimmed}'. Use push, pr, branch or tag."
        )),
    }
}

/// Full trigger match used by `git_trigger_fire`: the incoming event must
/// match the trigger selector and the ref must match the branch pattern.
pub fn git_trigger_matches(trigger: &GitTrigger, incoming_event: &str, ref_name: &str) -> bool {
    event_selector_matches(&trigger.event, incoming_event)
        && branch_pattern_matches(&trigger.branch_pattern, ref_name)
}

// -- Git trigger types -------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitTrigger {
    pub id: String,
    pub name: String,
    pub repo_dir: String,
    pub event: String,
    pub branch_pattern: String,
    pub prompt: String,
    pub crew_id: Option<String>,
    pub team_id: Option<String>,
    pub enabled: bool,
    pub last_fired_at_ms: Option<i64>,
    pub fire_count: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct GitTriggerInput {
    #[serde(default)]
    pub name: String,
    pub repo_dir: String,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub branch_pattern: String,
    pub prompt: String,
    #[serde(default)]
    pub crew_id: Option<String>,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// Sparse trigger update. Absent fields keep their stored value; an empty
/// `crew_id` / `team_id` clears the optional link.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GitTriggerPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub repo_dir: Option<String>,
    #[serde(default)]
    pub event: Option<String>,
    #[serde(default)]
    pub branch_pattern: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub crew_id: Option<String>,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitTriggerRun {
    pub id: String,
    pub trigger_id: String,
    pub event: String,
    pub ref_name: String,
    pub status: String,
    pub detail: Option<String>,
    pub session_id: Option<String>,
    pub created_at_ms: i64,
}

struct ValidatedTrigger {
    name: String,
    repo_dir: String,
    event: String,
    branch_pattern: String,
    prompt: String,
    crew_id: Option<String>,
    team_id: Option<String>,
    enabled: bool,
}

fn normalize_repo_dir(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("A git trigger needs a repository directory.".to_string());
    }
    if trimmed.len() > 2048 {
        return Err("The repository directory is too long.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("The repository directory contains an unsupported character.".to_string());
    }
    let bytes = trimmed.as_bytes();
    let mut end = bytes.len();
    while end > 1 && (bytes[end - 1] == b'/' || bytes[end - 1] == b'\\') {
        // Keep drive roots like `C:\` and the POSIX root `/`.
        if end == 3 && bytes[1] == b':' {
            break;
        }
        end -= 1;
    }
    Ok(trimmed[..end].to_string())
}

fn normalize_optional_id(raw: Option<&str>, label: &str) -> Result<Option<String>, String> {
    let Some(value) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > 200 {
        return Err(format!("The {label} is too long (max 200 characters)."));
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(format!("The {label} contains an unsupported character."));
    }
    Ok(Some(value.to_string()))
}

fn derive_trigger_name(name: &str, prompt: &str) -> String {
    if let Some(explicit) = Some(name.trim()).filter(|value| !value.is_empty()) {
        return truncate_chars(explicit, 120);
    }
    let single = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    let short = truncate_chars(&single, 52);
    if short.is_empty() {
        "Git trigger".to_string()
    } else if single.chars().count() > 52 {
        format!("{short}...")
    } else {
        short
    }
}

fn validate_trigger_input(input: &GitTriggerInput) -> Result<ValidatedTrigger, String> {
    let repo_dir = normalize_repo_dir(&input.repo_dir)?;
    let event = normalize_trigger_event(&input.event)?;
    let branch_pattern = {
        let trimmed = input.branch_pattern.trim();
        if trimmed.is_empty() {
            "*".to_string()
        } else {
            if trimmed.len() > 512 {
                return Err("The branch pattern is too long (max 512 characters).".to_string());
            }
            if trimmed.chars().any(|c| c.is_control()) {
                return Err("The branch pattern contains an unsupported character.".to_string());
            }
            trimmed.to_string()
        }
    };
    let prompt = input.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("A git trigger needs a non-empty prompt.".to_string());
    }
    if prompt.len() > 128 * 1024 {
        return Err("The git trigger prompt is too large (max 128 KiB).".to_string());
    }
    let crew_id = normalize_optional_id(input.crew_id.as_deref(), "Crew id")?;
    let team_id = normalize_optional_id(input.team_id.as_deref(), "team id")?;
    let name = derive_trigger_name(&input.name, &prompt);
    Ok(ValidatedTrigger {
        name,
        repo_dir,
        event,
        branch_pattern,
        prompt,
        crew_id,
        team_id,
        enabled: input.enabled.unwrap_or(true),
    })
}

const TRIGGER_COLUMNS: &str = "id, name, repo_dir, event, branch_pattern, prompt, crew_id, team_id, enabled, last_fired_at_ms, fire_count, created_at_ms, updated_at_ms";

fn row_to_trigger(row: &rusqlite::Row<'_>) -> rusqlite::Result<GitTrigger> {
    Ok(GitTrigger {
        id: row.get(0)?,
        name: row.get(1)?,
        repo_dir: row.get(2)?,
        event: row.get(3)?,
        branch_pattern: row.get(4)?,
        prompt: row.get(5)?,
        crew_id: row.get(6)?,
        team_id: row.get(7)?,
        enabled: row.get::<_, i64>(8)? != 0,
        last_fired_at_ms: row.get(9)?,
        fire_count: row.get(10)?,
        created_at_ms: row.get(11)?,
        updated_at_ms: row.get(12)?,
    })
}

fn get_trigger_in_conn(conn: &Connection, id: &str) -> Result<Option<GitTrigger>, String> {
    ensure_schema(conn)?;
    conn.query_row(
        &format!("SELECT {TRIGGER_COLUMNS} FROM git_triggers WHERE id = ?1"),
        params![id],
        row_to_trigger,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn list_triggers_in_conn(
    conn: &Connection,
    repo_dir: Option<&str>,
) -> Result<Vec<GitTrigger>, String> {
    ensure_schema(conn)?;
    let mut out = Vec::new();
    let normalized_filter = repo_dir
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .map(normalize_repo_dir)
        .transpose()?;
    match normalized_filter.as_deref() {
        Some(dir) => {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {TRIGGER_COLUMNS} FROM git_triggers
                     WHERE repo_dir = ?1 ORDER BY created_at_ms DESC, rowid DESC"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![dir], row_to_trigger)
                .map_err(|e| e.to_string())?;
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
        None => {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {TRIGGER_COLUMNS} FROM git_triggers
                     ORDER BY created_at_ms DESC, rowid DESC"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], row_to_trigger)
                .map_err(|e| e.to_string())?;
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(out)
}

fn create_trigger_in_conn(
    conn: &Connection,
    input: GitTriggerInput,
    now: i64,
) -> Result<GitTrigger, String> {
    ensure_schema(conn)?;
    let validated = validate_trigger_input(&input)?;
    let id = format!("gt-{}", uuid::Uuid::new_v4());
    conn.execute(
        "INSERT INTO git_triggers
           (id, name, repo_dir, event, branch_pattern, prompt, crew_id, team_id,
            enabled, last_fired_at_ms, fire_count, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, 0, ?10, ?10)",
        params![
            id,
            validated.name,
            validated.repo_dir,
            validated.event,
            validated.branch_pattern,
            validated.prompt,
            validated.crew_id,
            validated.team_id,
            if validated.enabled { 1 } else { 0 },
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    get_trigger_in_conn(conn, &id)?.ok_or_else(|| "The git trigger was not persisted.".to_string())
}

fn update_trigger_in_conn(
    conn: &Connection,
    id: &str,
    patch: GitTriggerPatch,
    now: i64,
) -> Result<GitTrigger, String> {
    ensure_schema(conn)?;
    let existing =
        get_trigger_in_conn(conn, id)?.ok_or_else(|| format!("Git trigger '{id}' not found."))?;
    let crew_id = match patch.crew_id {
        Some(value) => value,
        None => existing.crew_id.clone().unwrap_or_default(),
    };
    let team_id = match patch.team_id {
        Some(value) => value,
        None => existing.team_id.clone().unwrap_or_default(),
    };
    let input = GitTriggerInput {
        name: patch.name.unwrap_or_else(|| existing.name.clone()),
        repo_dir: patch.repo_dir.unwrap_or_else(|| existing.repo_dir.clone()),
        event: patch.event.unwrap_or_else(|| existing.event.clone()),
        branch_pattern: patch
            .branch_pattern
            .unwrap_or_else(|| existing.branch_pattern.clone()),
        prompt: patch.prompt.unwrap_or_else(|| existing.prompt.clone()),
        crew_id: Some(crew_id),
        team_id: Some(team_id),
        enabled: patch.enabled.or(Some(existing.enabled)),
    };
    let validated = validate_trigger_input(&input)?;
    conn.execute(
        "UPDATE git_triggers SET
           name = ?2, repo_dir = ?3, event = ?4, branch_pattern = ?5,
           prompt = ?6, crew_id = ?7, team_id = ?8, enabled = ?9,
           updated_at_ms = ?10
         WHERE id = ?1",
        params![
            id,
            validated.name,
            validated.repo_dir,
            validated.event,
            validated.branch_pattern,
            validated.prompt,
            validated.crew_id,
            validated.team_id,
            if validated.enabled { 1 } else { 0 },
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    get_trigger_in_conn(conn, id)?.ok_or_else(|| format!("Git trigger '{id}' not found."))
}

fn delete_trigger_in_conn(conn: &Connection, id: &str) -> Result<bool, String> {
    ensure_schema(conn)?;
    let changed = conn
        .execute("DELETE FROM git_triggers WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn prune_trigger_runs_in_conn(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "DELETE FROM git_trigger_runs
          WHERE rowid NOT IN (
            SELECT rowid FROM git_trigger_runs
             ORDER BY created_at_ms DESC, rowid DESC
             LIMIT ?1
          )",
        params![MAX_GIT_TRIGGER_RUNS as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_trigger_run_in_conn(
    conn: &Connection,
    trigger_id: &str,
    event: &str,
    ref_name: &str,
    status: &str,
    detail: Option<&str>,
    session_id: Option<&str>,
    now: i64,
) -> Result<GitTriggerRun, String> {
    ensure_schema(conn)?;
    let status = status.trim().to_ascii_lowercase();
    if !matches!(status.as_str(), "fired" | "failed" | "skipped") {
        return Err(format!(
            "Unknown git trigger run status '{status}'. Use fired, failed or skipped."
        ));
    }
    let id = format!("gtr-{}", uuid::Uuid::new_v4());
    let detail = detail.map(|value| bound_error(value));
    conn.execute(
        "INSERT INTO git_trigger_runs
           (id, trigger_id, event, ref_name, status, detail, session_id, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![id, trigger_id, event, ref_name, status, detail, session_id, now,],
    )
    .map_err(|e| e.to_string())?;
    prune_trigger_runs_in_conn(conn)?;
    Ok(GitTriggerRun {
        id,
        trigger_id: trigger_id.to_string(),
        event: event.to_string(),
        ref_name: ref_name.to_string(),
        status,
        detail,
        session_id: session_id.map(str::to_string),
        created_at_ms: now,
    })
}

fn mark_trigger_attempt_in_conn(
    conn: &Connection,
    trigger_id: &str,
    now: i64,
    fired: bool,
) -> Result<(), String> {
    ensure_schema(conn)?;
    if fired {
        conn.execute(
            "UPDATE git_triggers
                SET last_fired_at_ms = ?2,
                    fire_count = fire_count + 1,
                    updated_at_ms = ?2
              WHERE id = ?1",
            params![trigger_id, now],
        )
        .map_err(|e| e.to_string())?;
    } else {
        conn.execute(
            "UPDATE git_triggers
                SET last_fired_at_ms = ?2, updated_at_ms = ?2
              WHERE id = ?1",
            params![trigger_id, now],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn recent_duplicate_fired_in_conn(
    conn: &Connection,
    trigger_id: &str,
    event: &str,
    ref_name: &str,
    now: i64,
    window_ms: i64,
) -> Result<bool, String> {
    ensure_schema(conn)?;
    let cutoff = now.saturating_sub(window_ms.max(0));
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM git_trigger_runs
              WHERE trigger_id = ?1 AND event = ?2 AND ref_name = ?3
                AND status = 'fired' AND created_at_ms >= ?4
              ORDER BY created_at_ms DESC, rowid DESC
              LIMIT 1",
            params![trigger_id, event, ref_name, cutoff],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(found.is_some())
}

fn list_trigger_runs_in_conn(
    conn: &Connection,
    trigger_id: Option<&str>,
    limit: usize,
) -> Result<Vec<GitTriggerRun>, String> {
    ensure_schema(conn)?;
    let limit = limit.clamp(1, 200) as i64;
    let mut out = Vec::new();
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<GitTriggerRun> {
        Ok(GitTriggerRun {
            id: row.get(0)?,
            trigger_id: row.get(1)?,
            event: row.get(2)?,
            ref_name: row.get(3)?,
            status: row.get(4)?,
            detail: row.get(5)?,
            session_id: row.get(6)?,
            created_at_ms: row.get(7)?,
        })
    };
    match trigger_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(trigger_id) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, trigger_id, event, ref_name, status, detail, session_id, created_at_ms
                       FROM git_trigger_runs
                      WHERE trigger_id = ?1
                      ORDER BY created_at_ms DESC, rowid DESC
                      LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![trigger_id, limit], map_row)
                .map_err(|e| e.to_string())?;
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
        None => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, trigger_id, event, ref_name, status, detail, session_id, created_at_ms
                       FROM git_trigger_runs
                      ORDER BY created_at_ms DESC, rowid DESC
                      LIMIT ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![limit], map_row)
                .map_err(|e| e.to_string())?;
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(out)
}

// -- Git trigger commands ----------------------------------------------------

#[tauri::command]
pub fn git_trigger_create(
    app_handle: AppHandle,
    input: GitTriggerInput,
) -> Result<GitTrigger, String> {
    let conn = db_conn(&app_handle)?;
    create_trigger_in_conn(&conn, input, now_ms())
}

#[tauri::command]
pub fn git_trigger_list(
    app_handle: AppHandle,
    repo_dir: Option<String>,
) -> Result<Vec<GitTrigger>, String> {
    let conn = db_conn(&app_handle)?;
    let filter = repo_dir
        .as_deref()
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .map(normalize_repo_dir)
        .transpose()?;
    list_triggers_in_conn(&conn, filter.as_deref())
}

#[tauri::command]
pub fn git_trigger_update(
    app_handle: AppHandle,
    id: String,
    patch: GitTriggerPatch,
) -> Result<GitTrigger, String> {
    let conn = db_conn(&app_handle)?;
    update_trigger_in_conn(&conn, &id, patch, now_ms())
}

#[tauri::command]
pub fn git_trigger_delete(app_handle: AppHandle, id: String) -> Result<bool, String> {
    let conn = db_conn(&app_handle)?;
    delete_trigger_in_conn(&conn, &id)
}

#[tauri::command]
pub fn git_trigger_runs(
    app_handle: AppHandle,
    trigger_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<GitTriggerRun>, String> {
    let conn = db_conn(&app_handle)?;
    list_trigger_runs_in_conn(&conn, trigger_id.as_deref(), limit.unwrap_or(100))
}

/// Fire every trigger in `repo_dir` that matches the incoming git event and
/// ref. Disabled and recently-duplicate triggers are recorded as `skipped`.
///
/// When a trigger names a `crew_id`, the prompt (with the bounded 8 KiB event
/// payload appended) runs through the existing Crew bot runner. When `crew_id`
/// is absent, the prompt starts a normal harness session in `repo_dir` through
/// the public `harness_start_session` helper; if that helper rejects the start
/// (for example no provider configured) the run is recorded as `failed` with
/// the honest error rather than silently dropped.
#[tauri::command]
pub async fn git_trigger_fire(
    app_handle: AppHandle,
    repo_dir: String,
    event: String,
    ref_name: String,
    payload: Option<String>,
) -> Result<Vec<GitTriggerRun>, String> {
    let repo = normalize_repo_dir(&repo_dir)?;
    let incoming = normalize_incoming_event(&event)?;
    let ref_name = ref_name.trim().to_string();
    if ref_name.is_empty() {
        return Err("A git trigger event needs a non-empty ref name.".to_string());
    }
    let triggers = {
        let conn = db_conn(&app_handle)?;
        list_triggers_in_conn(&conn, Some(&repo))?
    };
    let mut runs = Vec::new();
    for trigger in triggers {
        if !git_trigger_matches(&trigger, &incoming, &ref_name) {
            continue;
        }
        let now = now_ms();
        if !trigger.enabled {
            let conn = db_conn(&app_handle)?;
            let run = record_trigger_run_in_conn(
                &conn,
                &trigger.id,
                &incoming,
                &ref_name,
                "skipped",
                Some("trigger disabled"),
                None,
                now,
            )?;
            runs.push(run);
            continue;
        }
        {
            let conn = db_conn(&app_handle)?;
            if recent_duplicate_fired_in_conn(
                &conn,
                &trigger.id,
                &incoming,
                &ref_name,
                now,
                GIT_TRIGGER_DEDUPE_WINDOW_MS,
            )? {
                let run = record_trigger_run_in_conn(
                    &conn,
                    &trigger.id,
                    &incoming,
                    &ref_name,
                    "skipped",
                    Some("duplicate event suppressed within dedupe window"),
                    None,
                    now,
                )?;
                runs.push(run);
                continue;
            }
        }
        let prompt =
            crate::scheduled_tasks::append_payload_to_prompt(&trigger.prompt, payload.as_deref());
        let fired: Result<(Option<String>, String), String> = match trigger
            .crew_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(crew_id) => {
                match crate::agent::bots::run_bot_by_name_or_id(&app_handle, crew_id, &prompt).await
                {
                    Ok(result) => Ok((
                        Some(result.session_id.clone()),
                        format!(
                            "crew bot {} fired; thread {}",
                            result.bot_id, result.thread_id
                        ),
                    )),
                    Err(error) => Err(error),
                }
            }
            None => {
                let opts = crate::agent::harness::HarnessOptions {
                    dir: repo.clone(),
                    session_id: None,
                    thread_id: None,
                    prompt,
                    attachments: Vec::new(),
                    system_prompt: None,
                    history: None,
                    model: None,
                    endpoint_url: None,
                    api_key: None,
                    max_turns: None,
                    mode: Some("agent".to_string()),
                    continuity_block: None,
                    provider: None,
                    thinking_mode: None,
                    thinking_level: None,
                    skills: None,
                    worktree: None,
                    remote_server_id: None,
                    fallback_provider: None,
                    fallback_model: None,
                    fallback_endpoint_url: None,
                    fallback_api_key: None,
                    fresh: Some(true),
                    auto_approve_plan: Some(true),
                    scheduled_task_id: None,
                };
                match crate::agent::harness::harness_start_session(app_handle.clone(), opts).await {
                    Ok(session_id) => Ok((
                        Some(session_id.clone()),
                        format!("harness session {session_id} started"),
                    )),
                    Err(error) => Err(error),
                }
            }
        };
        let conn = db_conn(&app_handle)?;
        let run = match fired {
            Ok((session_id, detail)) => {
                let run = record_trigger_run_in_conn(
                    &conn,
                    &trigger.id,
                    &incoming,
                    &ref_name,
                    "fired",
                    Some(&detail),
                    session_id.as_deref(),
                    now,
                )?;
                mark_trigger_attempt_in_conn(&conn, &trigger.id, now, true)?;
                run
            }
            Err(error) => {
                let detail = bound_error(&error);
                let run = record_trigger_run_in_conn(
                    &conn,
                    &trigger.id,
                    &incoming,
                    &ref_name,
                    "failed",
                    Some(&detail),
                    None,
                    now,
                )?;
                mark_trigger_attempt_in_conn(&conn, &trigger.id, now, false)?;
                run
            }
        };
        runs.push(run);
    }
    Ok(runs)
}

// -- Git hook installation ---------------------------------------------------

const HOOK_TEMPLATE: &str = r#"#!/bin/sh
__HARU_HOOK_MARKER__
# Installed by HARU Aleph Code for local git triggers.
# Never overwrites existing hooks. Set HARU_CLOUD_RUNTIME_HOOK_URL to POST a
# small JSON event to your local bridge; failures are ignored so commits work.
event="push"
branch="$(git symbolic-ref --quiet --short HEAD 2>/dev/null || true)"
if [ -z "$branch" ]; then
  branch="$(git rev-parse --short HEAD 2>/dev/null || true)"
fi
ref_name=""
if [ -n "$branch" ]; then
  case "$branch" in
    refs/*) ref_name="$branch" ;;
    *) ref_name="refs/heads/$branch" ;;
  esac
fi
if [ -n "${HARU_CLOUD_RUNTIME_HOOK_URL:-}" ] && command -v curl >/dev/null 2>&1; then
  payload=$(printf '{"event":"%s","ref_name":"%s"}' "$event" "$ref_name")
  curl -fsS -m 5 -X POST "$HARU_CLOUD_RUNTIME_HOOK_URL" \
    -H 'content-type: application/json' --data "$payload" >/dev/null 2>&1 || true
fi
exit 0
"#;

/// The marked post-commit hook script installed by
/// `git_trigger_install_hook`.
pub fn git_trigger_hook_script() -> String {
    HOOK_TEMPLATE.replace("__HARU_HOOK_MARKER__", HOOK_MARKER)
}

fn install_git_hook_in_dir(repo_dir: &str) -> Result<String, String> {
    let repo = normalize_repo_dir(repo_dir)?;
    let repo_path = std::path::Path::new(&repo);
    let git_dir = repo_path.join(".git");
    if !git_dir.is_dir() {
        return Err(format!("Not a git repository (no .git directory): {repo}"));
    }
    let hooks_dir = git_dir.join("hooks");
    std::fs::create_dir_all(&hooks_dir)
        .map_err(|e| format!("Could not create the hooks directory: {e}"))?;
    let hook_path = hooks_dir.join("post-commit");
    if hook_path.exists() {
        return Err(format!(
            "A post-commit hook already exists at {}; refusing to overwrite it.",
            hook_path.display()
        ));
    }
    let script = git_trigger_hook_script();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o755);
    }
    let mut file = options
        .open(&hook_path)
        .map_err(|e| format!("Could not write the post-commit hook: {e}"))?;
    use std::io::Write;
    file.write_all(script.as_bytes())
        .map_err(|e| format!("Could not write the post-commit hook: {e}"))?;
    Ok(hook_path.to_string_lossy().to_string())
}

/// Write only a new marked `post-commit` hook under `<repo_dir>/.git/hooks/`.
/// Existing hooks are never overwritten; the command returns the written path.
#[tauri::command]
pub fn git_trigger_install_hook(app_handle: AppHandle, repo_dir: String) -> Result<String, String> {
    let _ = db_conn(&app_handle)?;
    install_git_hook_in_dir(&repo_dir)
}

// -- Cloud worker types ------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudWorker {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub base_url: String,
    pub auth_secret_key: Option<String>,
    pub capabilities: Vec<String>,
    pub status: String,
    pub last_seen_ms: Option<i64>,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CloudWorkerInput {
    #[serde(default)]
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Sparse worker update. `token: Some("")` clears the stored token; `None`
/// keeps it. A non-empty token replaces it in the encrypted secret store.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CloudWorkerPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudWorkerTestResult {
    pub worker_id: String,
    pub kind: String,
    pub ok: bool,
    pub status: String,
    pub detail: Option<String>,
    pub agent_count: Option<usize>,
    pub last_seen_ms: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudDispatch {
    pub id: String,
    pub worker_id: String,
    pub kind: String,
    pub bot_id: Option<String>,
    pub crew_id: Option<String>,
    pub prompt: Option<String>,
    pub status: String,
    pub remote_id: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

// -- Cloud worker validation and secrets -------------------------------------

/// Encrypted-vault key for a worker's bearer token. Worker ids contain hyphens,
/// while `crate::secrets_store` only accepts environment-style keys, so the id
/// is sanitized to lowercase letters/digits/underscores.
pub fn secret_key_for_worker(id: &str) -> String {
    let mut sanitized: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        sanitized = "worker".to_string();
    }
    if sanitized.len() > 96 {
        sanitized.truncate(96);
    }
    format!("cloud_worker_{sanitized}_token")
}

fn normalize_worker_kind(raw: &str) -> Result<String, String> {
    let kind = raw.trim().to_ascii_lowercase().replace('-', "_");
    match kind.as_str() {
        "crew" => Ok("crew".to_string()),
        "haru_server" | "haruserver" => Ok("haru_server".to_string()),
        "ssh" => Ok("ssh".to_string()),
        "custom" => Ok("custom".to_string()),
        other => Err(format!(
            "Unknown cloud worker kind '{other}'. Use crew, haru_server, ssh or custom."
        )),
    }
}

/// Validate and normalize an HTTP(S) base URL. Rejects non-http schemes,
/// embedded credentials, whitespace/control characters, query strings and
/// fragments so the stored address is safe to append fixed API paths to.
pub fn validate_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("A cloud worker needs a base URL.".to_string());
    }
    if trimmed.len() > 2048 {
        return Err("The base URL is too long (max 2048 characters).".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("The base URL must not contain spaces or control characters.".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("The base URL must start with http:// or https://.".to_string());
    }
    let parsed =
        url::Url::parse(trimmed).map_err(|_| "The base URL is not a valid URL.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("The base URL must use http:// or https://.".to_string());
    }
    if parsed.host_str().unwrap_or("").trim().is_empty() {
        return Err("The base URL needs a host.".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(
            "The base URL must not embed credentials; store the bearer token separately."
                .to_string(),
        );
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("The base URL must not include a query string or fragment.".to_string());
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

fn validate_token(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.len() > 4096 {
        return Err("The worker token is too long (max 4096 characters).".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("The worker token contains an unsupported character.".to_string());
    }
    Ok(trimmed.to_string())
}

struct NormalizedWorker {
    name: String,
    kind: String,
    base_url: String,
    capabilities: Vec<String>,
}

fn validate_worker_fields(
    name: &str,
    kind: &str,
    base_url: &str,
    capabilities: &[String],
) -> Result<NormalizedWorker, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err("Give the cloud worker a name of 1–64 characters.".to_string());
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("The cloud worker name contains an unsupported character.".to_string());
    }
    let kind = normalize_worker_kind(kind)?;
    let base_url = if kind == "ssh" {
        let trimmed = base_url.trim();
        if trimmed.len() > 512 || trimmed.chars().any(|c| c.is_control()) {
            return Err("The SSH worker reference is invalid.".to_string());
        }
        trimmed.to_string()
    } else {
        validate_base_url(base_url)?
    };
    let mut cleaned = Vec::new();
    for capability in capabilities {
        let value = capability.trim();
        if value.is_empty() {
            continue;
        }
        if value.chars().count() > 64 {
            return Err("A worker capability is too long (max 64 characters).".to_string());
        }
        if value.chars().any(|c| c.is_control()) {
            return Err("A worker capability contains an unsupported character.".to_string());
        }
        if !cleaned.iter().any(|existing: &String| existing == value) {
            cleaned.push(value.to_string());
        }
        if cleaned.len() >= 32 {
            break;
        }
    }
    Ok(NormalizedWorker {
        name: name.to_string(),
        kind,
        base_url,
        capabilities: cleaned,
    })
}

async fn load_worker_token(app: &AppHandle, worker: &CloudWorker) -> Result<String, String> {
    let Some(key) = worker
        .auth_secret_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    else {
        return Ok(String::new());
    };
    let entries = crate::secrets_store::list(app, Some("global".to_string()), None)?;
    let Some(entry) = entries.into_iter().find(|entry| entry.key == key) else {
        return Err(format!(
            "The stored token for cloud worker '{}' is missing. Update the worker to set it again.",
            worker.name
        ));
    };
    crate::secrets_store::secrets_reveal(app.clone(), entry.id).await
}

async fn delete_worker_secret(app: &AppHandle, key: &str) -> Result<(), String> {
    let entries = crate::secrets_store::list(app, Some("global".to_string()), None)?;
    if let Some(entry) = entries.into_iter().find(|entry| entry.key == key) {
        crate::secrets_store::secrets_delete(app.clone(), entry.id).await?;
    }
    Ok(())
}

// -- Cloud worker CRUD -------------------------------------------------------

const WORKER_COLUMNS: &str = "id, name, kind, base_url, auth_secret_key, capabilities_json, status, last_seen_ms, last_error, created_at_ms, updated_at_ms";

fn row_to_worker(row: &rusqlite::Row<'_>) -> rusqlite::Result<CloudWorker> {
    let capabilities_json: String = row.get(5)?;
    let capabilities = serde_json::from_str::<Vec<String>>(&capabilities_json).unwrap_or_default();
    Ok(CloudWorker {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        base_url: row.get(3)?,
        auth_secret_key: row.get(4)?,
        capabilities,
        status: row
            .get::<_, String>(6)
            .unwrap_or_else(|_| "unknown".to_string()),
        last_seen_ms: row.get(7)?,
        last_error: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn get_worker_in_conn(conn: &Connection, id: &str) -> Result<Option<CloudWorker>, String> {
    ensure_schema(conn)?;
    conn.query_row(
        &format!("SELECT {WORKER_COLUMNS} FROM cloud_workers WHERE id = ?1"),
        params![id],
        row_to_worker,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn list_workers_in_conn(conn: &Connection) -> Result<Vec<CloudWorker>, String> {
    ensure_schema(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {WORKER_COLUMNS} FROM cloud_workers
             ORDER BY name COLLATE NOCASE, id"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_worker)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn insert_worker_in_conn(
    conn: &Connection,
    id: &str,
    fields: &NormalizedWorker,
    secret_key: Option<&str>,
    now: i64,
) -> Result<CloudWorker, String> {
    ensure_schema(conn)?;
    let capabilities_json =
        serde_json::to_string(&fields.capabilities).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO cloud_workers
           (id, name, kind, base_url, auth_secret_key, capabilities_json,
            status, last_seen_ms, last_error, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'unknown', NULL, NULL, ?7, ?7)",
        params![
            id,
            fields.name,
            fields.kind,
            fields.base_url,
            secret_key,
            capabilities_json,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    get_worker_in_conn(conn, id)?.ok_or_else(|| "The cloud worker was not persisted.".to_string())
}

fn update_worker_in_conn(
    conn: &Connection,
    id: &str,
    fields: &NormalizedWorker,
    secret_update: Option<Option<String>>,
    now: i64,
) -> Result<CloudWorker, String> {
    ensure_schema(conn)?;
    let existing =
        get_worker_in_conn(conn, id)?.ok_or_else(|| format!("Cloud worker '{id}' not found."))?;
    let new_secret_key = match secret_update {
        Some(value) => value,
        None => existing.auth_secret_key.clone(),
    };
    let endpoint_changed = existing.kind != fields.kind || existing.base_url != fields.base_url;
    let (status, last_seen_ms, last_error) = if endpoint_changed {
        ("unknown".to_string(), None, None)
    } else {
        (
            existing.status.clone(),
            existing.last_seen_ms,
            existing.last_error.clone(),
        )
    };
    let capabilities_json =
        serde_json::to_string(&fields.capabilities).map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE cloud_workers SET
           name = ?2, kind = ?3, base_url = ?4, auth_secret_key = ?5,
           capabilities_json = ?6, status = ?7, last_seen_ms = ?8,
           last_error = ?9, updated_at_ms = ?10
         WHERE id = ?1",
        params![
            id,
            fields.name,
            fields.kind,
            fields.base_url,
            new_secret_key,
            capabilities_json,
            status,
            last_seen_ms,
            last_error,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    get_worker_in_conn(conn, id)?.ok_or_else(|| format!("Cloud worker '{id}' not found."))
}

fn delete_worker_in_conn(conn: &Connection, id: &str) -> Result<bool, String> {
    ensure_schema(conn)?;
    let changed = conn
        .execute("DELETE FROM cloud_workers WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn update_worker_status_in_conn(
    conn: &Connection,
    id: &str,
    status: &str,
    last_seen_ms: Option<i64>,
    last_error: Option<&str>,
    now: i64,
) -> Result<CloudWorker, String> {
    ensure_schema(conn)?;
    let existing =
        get_worker_in_conn(conn, id)?.ok_or_else(|| format!("Cloud worker '{id}' not found."))?;
    let status = match status {
        "online" | "offline" | "error" | "unknown" => status,
        _ => "error",
    };
    let last_seen = last_seen_ms.or(existing.last_seen_ms);
    let last_error = last_error.map(bound_error);
    conn.execute(
        "UPDATE cloud_workers
            SET status = ?2, last_seen_ms = ?3, last_error = ?4, updated_at_ms = ?5
          WHERE id = ?1",
        params![id, status, last_seen, last_error, now],
    )
    .map_err(|e| e.to_string())?;
    get_worker_in_conn(conn, id)?.ok_or_else(|| format!("Cloud worker '{id}' not found."))
}

fn load_worker(app: &AppHandle, id: &str) -> Result<CloudWorker, String> {
    let conn = db_conn(app)?;
    get_worker_in_conn(&conn, id)?.ok_or_else(|| format!("Cloud worker '{id}' not found."))
}

// -- Cloud dispatch helpers --------------------------------------------------

const DISPATCH_COLUMNS: &str = "id, worker_id, kind, bot_id, crew_id, prompt, status, remote_id, error, created_at_ms, updated_at_ms";

fn row_to_dispatch(row: &rusqlite::Row<'_>) -> rusqlite::Result<CloudDispatch> {
    Ok(CloudDispatch {
        id: row.get(0)?,
        worker_id: row.get(1)?,
        kind: row.get(2)?,
        bot_id: row.get(3)?,
        crew_id: row.get(4)?,
        prompt: row.get(5)?,
        status: row.get(6)?,
        remote_id: row.get(7)?,
        error: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn prune_dispatches_in_conn(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "DELETE FROM cloud_dispatches
          WHERE rowid NOT IN (
            SELECT rowid FROM cloud_dispatches
             ORDER BY created_at_ms DESC, rowid DESC
             LIMIT ?1
          )",
        params![MAX_CLOUD_DISPATCHES as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_dispatch_in_conn(
    conn: &Connection,
    id: &str,
    worker_id: &str,
    kind: &str,
    bot_id: Option<&str>,
    crew_id: Option<&str>,
    prompt: Option<&str>,
    status: &str,
    remote_id: Option<&str>,
    error: Option<&str>,
    now: i64,
) -> Result<CloudDispatch, String> {
    ensure_schema(conn)?;
    let kind = kind.trim().to_ascii_lowercase();
    if !matches!(kind.as_str(), "crew_task" | "bot_deploy" | "health_check") {
        return Err(format!(
            "Unknown cloud dispatch kind '{kind}'. Use crew_task, bot_deploy or health_check."
        ));
    }
    let status = status.trim().to_ascii_lowercase();
    if !matches!(
        status.as_str(),
        "queued" | "sent" | "running" | "completed" | "failed"
    ) {
        return Err(format!(
            "Unknown cloud dispatch status '{status}'. Use queued, sent, running, completed or failed."
        ));
    }
    let error = error.map(bound_error);
    conn.execute(
        "INSERT INTO cloud_dispatches
           (id, worker_id, kind, bot_id, crew_id, prompt, status, remote_id,
            error, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![id, worker_id, kind, bot_id, crew_id, prompt, status, remote_id, error, now,],
    )
    .map_err(|e| e.to_string())?;
    prune_dispatches_in_conn(conn)?;
    get_dispatch_in_conn(conn, id)?
        .ok_or_else(|| "The cloud dispatch was not persisted.".to_string())
}

fn get_dispatch_in_conn(conn: &Connection, id: &str) -> Result<Option<CloudDispatch>, String> {
    ensure_schema(conn)?;
    conn.query_row(
        &format!("SELECT {DISPATCH_COLUMNS} FROM cloud_dispatches WHERE id = ?1"),
        params![id],
        row_to_dispatch,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn update_dispatch_fields(
    conn: &Connection,
    id: &str,
    status: Option<&str>,
    crew_id: Option<Option<&str>>,
    remote_id: Option<Option<&str>>,
    error: Option<Option<&str>>,
    now: i64,
) -> Result<CloudDispatch, String> {
    ensure_schema(conn)?;
    let existing = get_dispatch_in_conn(conn, id)?
        .ok_or_else(|| format!("Cloud dispatch '{id}' not found."))?;
    let new_status = match status {
        Some(value) => {
            let lowered = value.trim().to_ascii_lowercase();
            if !matches!(
                lowered.as_str(),
                "queued" | "sent" | "running" | "completed" | "failed"
            ) {
                return Err(format!(
                    "Unknown cloud dispatch status '{value}'. Use queued, sent, running, completed or failed."
                ));
            }
            lowered
        }
        None => existing.status.clone(),
    };
    let new_crew_id = match crew_id {
        Some(value) => value.map(str::to_string),
        None => existing.crew_id.clone(),
    };
    let new_remote_id = match remote_id {
        Some(value) => value.map(str::to_string),
        None => existing.remote_id.clone(),
    };
    let new_error = match error {
        Some(value) => value.map(|text| bound_error(text)),
        None => existing.error.clone(),
    };
    conn.execute(
        "UPDATE cloud_dispatches
            SET status = ?2, crew_id = ?3, remote_id = ?4, error = ?5, updated_at_ms = ?6
          WHERE id = ?1",
        params![id, new_status, new_crew_id, new_remote_id, new_error, now],
    )
    .map_err(|e| e.to_string())?;
    get_dispatch_in_conn(conn, id)?.ok_or_else(|| format!("Cloud dispatch '{id}' not found."))
}

fn list_dispatches_in_conn(
    conn: &Connection,
    worker_id: Option<&str>,
    limit: usize,
) -> Result<Vec<CloudDispatch>, String> {
    ensure_schema(conn)?;
    let limit = limit.clamp(1, 200) as i64;
    let mut out = Vec::new();
    match worker_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(worker_id) => {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {DISPATCH_COLUMNS} FROM cloud_dispatches
                      WHERE worker_id = ?1
                      ORDER BY created_at_ms DESC, rowid DESC
                      LIMIT ?2"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![worker_id, limit], row_to_dispatch)
                .map_err(|e| e.to_string())?;
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
        None => {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {DISPATCH_COLUMNS} FROM cloud_dispatches
                      ORDER BY created_at_ms DESC, rowid DESC
                      LIMIT ?1"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![limit], row_to_dispatch)
                .map_err(|e| e.to_string())?;
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(out)
}

fn map_remote_task_status(status: &str) -> Option<&'static str> {
    match status.trim().to_ascii_lowercase().as_str() {
        "queued" | "pending" => Some("queued"),
        "running" | "starting" | "in_progress" | "active" => Some("running"),
        "completed" | "complete" | "done" | "succeeded" | "success" => Some("completed"),
        "failed" | "error" | "cancelled" | "canceled" | "aborted" | "timeout" | "timed_out" => {
            Some("failed")
        }
        _ => None,
    }
}

/// Validate a dispatch prompt before any network call.
pub fn validate_dispatch_prompt(prompt: &str) -> Result<String, String> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return Err("A cloud dispatch needs a non-empty prompt.".to_string());
    }
    if trimmed.len() > MAX_DISPATCH_PROMPT_BYTES {
        return Err(format!(
            "The dispatch prompt is too large (max {MAX_DISPATCH_PROMPT_BYTES} bytes)."
        ));
    }
    Ok(trimmed.to_string())
}

fn unsupported_dispatch_message(kind: &str) -> String {
    match kind {
        "haru_server" => "Cloud dispatch is not supported for 'haru_server' workers: haru-server exposes /health and /v1/tasks but no Crew bot profile sync endpoint. Register the server as a 'crew' worker to deploy and dispatch bots.".to_string(),
        "ssh" => "Cloud dispatch is not supported for 'ssh' workers: SSH hosts are reached through saved Remote Server profiles, not the cloud runtime.".to_string(),
        "custom" => "Cloud dispatch is not supported for 'custom' workers: no task protocol is configured. Use a 'crew' worker.".to_string(),
        other => format!(
            "Cloud dispatch is not supported for worker kind '{other}'. Use a 'crew' worker."
        ),
    }
}

fn ensure_dispatch_supported(kind: &str) -> Result<(), String> {
    if kind == "crew" {
        Ok(())
    } else {
        Err(unsupported_dispatch_message(kind))
    }
}

// -- Crew profile sync and task dispatch -------------------------------------

struct RemoteAgentSync {
    remote_agent_id: String,
}

/// Match a remote agent by exact id first, then case-insensitive name.
fn match_remote_agent<'a>(agents: &'a [CrewAgent], bot: &BotProfile) -> Option<&'a CrewAgent> {
    let local_id = bot.id.trim();
    if !local_id.is_empty() {
        if let Some(agent) = agents.iter().find(|agent| agent.id == local_id) {
            return Some(agent);
        }
    }
    let local_name = bot.name.trim();
    if local_name.is_empty() {
        return None;
    }
    agents
        .iter()
        .find(|agent| agent.name.trim().eq_ignore_ascii_case(local_name))
}

/// Only the public profile mapping is sent: memory notes, tools, avatar,
/// thread/session ids, permissions and credentials never leave the device.
fn sync_draft_from_profile(bot: &BotProfile) -> CrewAgentDraft {
    let persona = bot.persona.trim().to_string();
    CrewAgentDraft {
        name: bot.name.trim().to_string(),
        description: Some(persona.clone()),
        provider: bot
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        model: bot
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        system_prompt: Some(persona),
        cwd: Some(bot.dir.trim().to_string()),
    }
}

fn sync_patch_from_profile(bot: &BotProfile) -> CrewAgentPatch {
    let persona = bot.persona.trim().to_string();
    CrewAgentPatch {
        name: Some(bot.name.trim().to_string()),
        description: Some(persona.clone()),
        provider: Some(
            bot.provider
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
        ),
        model: Some(
            bot.model
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
        ),
        system_prompt: Some(persona),
        cwd: Some(bot.dir.trim().to_string()),
        status: None,
    }
}

async fn sync_bot_to_worker(
    client: &CrewClient,
    bot: &BotProfile,
) -> Result<RemoteAgentSync, String> {
    let agents = client
        .list_agents()
        .await
        .map_err(|error| error.to_string())?;
    if let Some(remote) = match_remote_agent(&agents, bot) {
        let patch = sync_patch_from_profile(bot);
        let updated = client
            .update_agent(&remote.id, &patch)
            .await
            .map_err(|error| error.to_string())?;
        let remote_agent_id = if updated.id.trim().is_empty() {
            remote.id.clone()
        } else {
            updated.id.trim().to_string()
        };
        return Ok(RemoteAgentSync { remote_agent_id });
    }
    let draft = sync_draft_from_profile(bot);
    let created = client
        .create_agent(&draft)
        .await
        .map_err(|error| error.to_string())?;
    let remote_agent_id = created.id.trim().to_string();
    if remote_agent_id.is_empty() {
        return Err("The Crew worker did not return an id for the synced agent.".to_string());
    }
    Ok(RemoteAgentSync { remote_agent_id })
}

fn mark_dispatch_failed(
    app: &AppHandle,
    worker_id: &str,
    dispatch_id: &str,
    raw_error: &str,
    token: &str,
) -> Result<CloudDispatch, String> {
    let message = bound_error(&redact_secret(raw_error, token));
    let now = now_ms();
    let conn = db_conn(app)?;
    let dispatch = update_dispatch_fields(
        &conn,
        dispatch_id,
        Some("failed"),
        None,
        None,
        Some(Some(&message)),
        now,
    )?;
    let _ = update_worker_status_in_conn(&conn, worker_id, "error", None, Some(&message), now);
    Ok(dispatch)
}

// -- Health probe ------------------------------------------------------------

fn health_url(base_url: &str) -> String {
    format!("{}/health", base_url.trim_end_matches('/'))
}

async fn probe_health(base_url: &str, token: &str) -> Result<String, (bool, String)> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(HEALTH_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| {
            (
                false,
                "Could not prepare the HTTP client for the health check.".to_string(),
            )
        })?;
    let mut request = client.get(health_url(base_url));
    if !token.trim().is_empty() {
        request = request.bearer_auth(token);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => {
            let offline = error.is_connect() || error.is_timeout();
            let message = if error.is_timeout() {
                format!("Health check timed out after {HEALTH_TIMEOUT_SECS}s.")
            } else if error.is_connect() {
                "Could not reach the worker's /health endpoint.".to_string()
            } else {
                "The health check request failed.".to_string()
            };
            return Err((offline, message));
        }
    };
    let status = response.status();
    let mut response = response;
    let mut body = Vec::new();
    loop {
        if body.len() >= MAX_HEALTH_BODY_BYTES {
            break;
        }
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = MAX_HEALTH_BODY_BYTES.saturating_sub(body.len());
                if remaining == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Ok(None) => break,
            Err(error) => {
                let offline = error.is_timeout();
                let message = if offline {
                    format!("Health check timed out after {HEALTH_TIMEOUT_SECS}s.")
                } else {
                    "Could not read the worker's /health response.".to_string()
                };
                return Err((offline, message));
            }
        }
    }
    if status.is_success() {
        let text = String::from_utf8_lossy(&body).trim().to_string();
        if text.is_empty() {
            Ok(format!("HTTP {} from /health", status.as_u16()))
        } else {
            Ok(format!(
                "HTTP {} from /health: {}",
                status.as_u16(),
                truncate_chars(&text, 200)
            ))
        }
    } else {
        Err((
            false,
            format!("Health check returned HTTP {}.", status.as_u16()),
        ))
    }
}

// -- Cloud worker commands ---------------------------------------------------

#[tauri::command]
pub fn cloud_worker_create(
    app_handle: AppHandle,
    input: CloudWorkerInput,
) -> Result<CloudWorker, String> {
    let token = match input
        .token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        Some(token) => Some(validate_token(token)?),
        None => None,
    };
    let fields = validate_worker_fields(
        &input.name,
        &input.kind,
        &input.base_url,
        &input.capabilities,
    )?;
    let id = format!("cw-{}", uuid::Uuid::new_v4());
    let secret_key = token.as_ref().map(|_| secret_key_for_worker(&id));
    let conn = db_conn(&app_handle)?;
    let worker = insert_worker_in_conn(&conn, &id, &fields, secret_key.as_deref(), now_ms())?;
    if let (Some(token), Some(key)) = (token.as_deref(), secret_key.as_deref()) {
        if let Err(error) = crate::secrets_store::set(&app_handle, key, token, "global", None) {
            let _ = delete_worker_in_conn(&conn, &id);
            return Err(error);
        }
    }
    Ok(worker)
}

#[tauri::command]
pub fn cloud_worker_list(app_handle: AppHandle) -> Result<Vec<CloudWorker>, String> {
    let conn = db_conn(&app_handle)?;
    list_workers_in_conn(&conn)
}

#[tauri::command]
pub async fn cloud_worker_update(
    app_handle: AppHandle,
    id: String,
    patch: CloudWorkerPatch,
) -> Result<CloudWorker, String> {
    let existing = load_worker(&app_handle, &id)?;
    let name = patch.name.as_deref().unwrap_or(existing.name.as_str());
    let kind = patch.kind.as_deref().unwrap_or(existing.kind.as_str());
    let base_url = patch
        .base_url
        .as_deref()
        .unwrap_or(existing.base_url.as_str());
    let capabilities: &[String] = match patch.capabilities.as_deref() {
        Some(value) => value,
        None => &existing.capabilities,
    };
    let fields = validate_worker_fields(name, kind, base_url, capabilities)?;
    let mut secret_update: Option<Option<String>> = None;
    if let Some(raw_token) = patch.token.as_deref() {
        let trimmed = raw_token.trim();
        if trimmed.is_empty() {
            if let Some(key) = existing
                .auth_secret_key
                .as_deref()
                .filter(|key| !key.is_empty())
            {
                delete_worker_secret(&app_handle, key).await?;
            }
            secret_update = Some(None);
        } else {
            let token = validate_token(trimmed)?;
            let key = existing
                .auth_secret_key
                .clone()
                .filter(|key| !key.is_empty())
                .unwrap_or_else(|| secret_key_for_worker(&existing.id));
            crate::secrets_store::set(&app_handle, &key, &token, "global", None)?;
            secret_update = Some(Some(key));
        }
    }
    let conn = db_conn(&app_handle)?;
    update_worker_in_conn(&conn, &id, &fields, secret_update, now_ms())
}

#[tauri::command]
pub async fn cloud_worker_delete(app_handle: AppHandle, id: String) -> Result<bool, String> {
    let worker = {
        let conn = db_conn(&app_handle)?;
        get_worker_in_conn(&conn, &id)?
    };
    let Some(worker) = worker else {
        return Ok(false);
    };
    if let Some(key) = worker
        .auth_secret_key
        .as_deref()
        .filter(|key| !key.is_empty())
    {
        delete_worker_secret(&app_handle, key).await?;
    }
    let conn = db_conn(&app_handle)?;
    delete_worker_in_conn(&conn, &id)
}

#[tauri::command]
pub async fn cloud_worker_test(
    app_handle: AppHandle,
    id: String,
) -> Result<CloudWorkerTestResult, String> {
    let worker = load_worker(&app_handle, &id)?;
    match worker.kind.as_str() {
        "ssh" => {
            let detail = "SSH cloud workers are not probed or dispatched directly. Save the host as a Remote Server profile and use it as a session target instead.".to_string();
            let now = now_ms();
            let conn = db_conn(&app_handle)?;
            let updated =
                update_worker_status_in_conn(&conn, &id, "unknown", None, Some(&detail), now)?;
            Ok(CloudWorkerTestResult {
                worker_id: id,
                kind: worker.kind,
                ok: false,
                status: updated.status,
                detail: Some(detail),
                agent_count: None,
                last_seen_ms: updated.last_seen_ms,
                last_error: updated.last_error,
            })
        }
        "crew" => {
            let token = load_worker_token(&app_handle, &worker).await?;
            let outcome = match CrewClient::new(&worker.base_url, &token) {
                Ok(client) => client.server_status().await,
                Err(error) => Err(error),
            };
            match outcome {
                Ok(status) => {
                    let now = now_ms();
                    let conn = db_conn(&app_handle)?;
                    let updated =
                        update_worker_status_in_conn(&conn, &id, "online", Some(now), None, now)?;
                    Ok(CloudWorkerTestResult {
                        worker_id: id,
                        kind: worker.kind,
                        ok: true,
                        status: updated.status,
                        detail: Some(format!(
                            "Connected; {} agent(s) visible.",
                            status.agent_count
                        )),
                        agent_count: Some(status.agent_count),
                        last_seen_ms: updated.last_seen_ms,
                        last_error: updated.last_error,
                    })
                }
                Err(error) => {
                    let message = bound_error(&redact_secret(&error.to_string(), &token));
                    let status = if matches!(error, CrewError::Unreachable { .. }) {
                        "offline"
                    } else {
                        "error"
                    };
                    let now = now_ms();
                    let conn = db_conn(&app_handle)?;
                    let updated = update_worker_status_in_conn(
                        &conn,
                        &id,
                        status,
                        None,
                        Some(&message),
                        now,
                    )?;
                    Ok(CloudWorkerTestResult {
                        worker_id: id,
                        kind: worker.kind,
                        ok: false,
                        status: updated.status,
                        detail: Some(message.clone()),
                        agent_count: None,
                        last_seen_ms: updated.last_seen_ms,
                        last_error: Some(message),
                    })
                }
            }
        }
        "haru_server" | "custom" => {
            let token = load_worker_token(&app_handle, &worker).await?;
            let now = now_ms();
            match probe_health(&worker.base_url, &token).await {
                Ok(detail) => {
                    let detail = bound_error(&redact_secret(&detail, &token));
                    let conn = db_conn(&app_handle)?;
                    let updated =
                        update_worker_status_in_conn(&conn, &id, "online", Some(now), None, now)?;
                    Ok(CloudWorkerTestResult {
                        worker_id: id,
                        kind: worker.kind,
                        ok: true,
                        status: updated.status,
                        detail: Some(detail),
                        agent_count: None,
                        last_seen_ms: updated.last_seen_ms,
                        last_error: updated.last_error,
                    })
                }
                Err((offline, raw_message)) => {
                    let message = bound_error(&redact_secret(&raw_message, &token));
                    let status = if offline { "offline" } else { "error" };
                    let conn = db_conn(&app_handle)?;
                    let updated = update_worker_status_in_conn(
                        &conn,
                        &id,
                        status,
                        None,
                        Some(&message),
                        now,
                    )?;
                    Ok(CloudWorkerTestResult {
                        worker_id: id,
                        kind: worker.kind,
                        ok: false,
                        status: updated.status,
                        detail: Some(message.clone()),
                        agent_count: None,
                        last_seen_ms: updated.last_seen_ms,
                        last_error: Some(message),
                    })
                }
            }
        }
        other => Err(format!("Unsupported cloud worker kind '{other}'.")),
    }
}

#[tauri::command]
pub async fn cloud_worker_dispatch_bot(
    app_handle: AppHandle,
    worker_id: String,
    bot_id: String,
    prompt: String,
) -> Result<CloudDispatch, String> {
    let prompt = validate_dispatch_prompt(&prompt)?;
    let worker = load_worker(&app_handle, &worker_id)?;
    ensure_dispatch_supported(&worker.kind)?;
    let bot = crate::agent::bots::find_bot(&app_handle, &bot_id)?;
    let token = load_worker_token(&app_handle, &worker).await?;
    let dispatch_id = format!("cd-{}", uuid::Uuid::new_v4());
    let now = now_ms();
    {
        let conn = db_conn(&app_handle)?;
        insert_dispatch_in_conn(
            &conn,
            &dispatch_id,
            &worker.id,
            "crew_task",
            Some(&bot.id),
            None,
            Some(&prompt),
            "queued",
            None,
            None,
            now,
        )?;
    }
    let client = match CrewClient::new(&worker.base_url, &token) {
        Ok(client) => client,
        Err(error) => {
            let message = redact_secret(&error.to_string(), &token);
            let _ = mark_dispatch_failed(&app_handle, &worker.id, &dispatch_id, &message, &token);
            return Err(bound_error(&message));
        }
    };
    let sync = match sync_bot_to_worker(&client, &bot).await {
        Ok(sync) => sync,
        Err(error) => {
            let message = redact_secret(&error, &token);
            let _ = mark_dispatch_failed(&app_handle, &worker.id, &dispatch_id, &message, &token);
            return Err(bound_error(&message));
        }
    };
    {
        let conn = db_conn(&app_handle)?;
        update_dispatch_fields(
            &conn,
            &dispatch_id,
            None,
            Some(Some(sync.remote_agent_id.as_str())),
            None,
            None,
            now_ms(),
        )?;
    }
    let draft = CrewTaskDraft {
        prompt,
        kind: None,
        dir: Some(bot.dir.trim().to_string()).filter(|dir| !dir.is_empty()),
        apply: None,
    };
    match client.create_task(&sync.remote_agent_id, &draft).await {
        Ok(accepted) => {
            let remote_id = if !accepted.task_id.trim().is_empty() {
                accepted.task_id.trim().to_string()
            } else {
                accepted.id.trim().to_string()
            };
            if remote_id.is_empty() {
                let message =
                    "The Crew worker accepted the task but returned no task id.".to_string();
                let _ =
                    mark_dispatch_failed(&app_handle, &worker.id, &dispatch_id, &message, &token);
                return Err(message);
            }
            let now = now_ms();
            let conn = db_conn(&app_handle)?;
            let dispatch = update_dispatch_fields(
                &conn,
                &dispatch_id,
                Some("sent"),
                None,
                Some(Some(remote_id.as_str())),
                Some(None),
                now,
            )?;
            let _ = update_worker_status_in_conn(&conn, &worker.id, "online", Some(now), None, now);
            Ok(dispatch)
        }
        Err(error) => {
            let message = redact_secret(&error.to_string(), &token);
            let _ = mark_dispatch_failed(&app_handle, &worker.id, &dispatch_id, &message, &token);
            Err(bound_error(&message))
        }
    }
}

#[tauri::command]
pub async fn cloud_worker_deploy_bot(
    app_handle: AppHandle,
    worker_id: String,
    bot_id: String,
) -> Result<CloudDispatch, String> {
    let worker = load_worker(&app_handle, &worker_id)?;
    ensure_dispatch_supported(&worker.kind)?;
    let bot = crate::agent::bots::find_bot(&app_handle, &bot_id)?;
    let token = load_worker_token(&app_handle, &worker).await?;
    let dispatch_id = format!("cd-{}", uuid::Uuid::new_v4());
    let now = now_ms();
    {
        let conn = db_conn(&app_handle)?;
        insert_dispatch_in_conn(
            &conn,
            &dispatch_id,
            &worker.id,
            "bot_deploy",
            Some(&bot.id),
            None,
            None,
            "queued",
            None,
            None,
            now,
        )?;
    }
    let client = match CrewClient::new(&worker.base_url, &token) {
        Ok(client) => client,
        Err(error) => {
            let message = redact_secret(&error.to_string(), &token);
            let _ = mark_dispatch_failed(&app_handle, &worker.id, &dispatch_id, &message, &token);
            return Err(bound_error(&message));
        }
    };
    match sync_bot_to_worker(&client, &bot).await {
        Ok(sync) => {
            let now = now_ms();
            let conn = db_conn(&app_handle)?;
            let dispatch = update_dispatch_fields(
                &conn,
                &dispatch_id,
                Some("sent"),
                Some(Some(sync.remote_agent_id.as_str())),
                Some(Some(sync.remote_agent_id.as_str())),
                Some(None),
                now,
            )?;
            let _ = update_worker_status_in_conn(&conn, &worker.id, "online", Some(now), None, now);
            Ok(dispatch)
        }
        Err(error) => {
            let message = redact_secret(&error, &token);
            let _ = mark_dispatch_failed(&app_handle, &worker.id, &dispatch_id, &message, &token);
            Err(bound_error(&message))
        }
    }
}

#[tauri::command]
pub fn cloud_worker_dispatches(
    app_handle: AppHandle,
    worker_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<CloudDispatch>, String> {
    let conn = db_conn(&app_handle)?;
    list_dispatches_in_conn(
        &conn,
        worker_id.as_deref(),
        limit.unwrap_or(100).clamp(1, 200),
    )
}

/// Reconcile one `crew_task` dispatch with the remote Crew worker's task list.
/// `bot_deploy` dispatches have no remote task and return an honest error.
#[tauri::command]
pub async fn cloud_worker_sync_dispatch(
    app_handle: AppHandle,
    dispatch_id: String,
) -> Result<CloudDispatch, String> {
    let dispatch = {
        let conn = db_conn(&app_handle)?;
        get_dispatch_in_conn(&conn, &dispatch_id)?
            .ok_or_else(|| format!("Cloud dispatch '{dispatch_id}' not found."))?
    };
    if dispatch.kind != "crew_task" {
        return Err(
            "Only crew_task dispatches can be reconciled with a remote Crew worker.".to_string(),
        );
    }
    let remote_task_id = dispatch
        .remote_id
        .clone()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "This dispatch has no remote task id to reconcile.".to_string())?;
    let agent_id = dispatch
        .crew_id
        .clone()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "This dispatch has no remote agent id to reconcile.".to_string())?;
    let worker = load_worker(&app_handle, &dispatch.worker_id)?;
    ensure_dispatch_supported(&worker.kind)?;
    let token = load_worker_token(&app_handle, &worker).await?;
    let client = CrewClient::new(&worker.base_url, &token)
        .map_err(|error| bound_error(&redact_secret(&error.to_string(), &token)))?;
    let tasks = client
        .list_tasks(&agent_id)
        .await
        .map_err(|error| bound_error(&redact_secret(&error.to_string(), &token)))?;
    let Some(task) = tasks.into_iter().find(|task| task.id == remote_task_id) else {
        return Err(format!(
            "Remote task '{remote_task_id}' was not found on worker '{}'.",
            worker.name
        ));
    };
    let now = now_ms();
    let mapped = map_remote_task_status(&task.status);
    let status = mapped.unwrap_or(dispatch.status.as_str());
    let error_update: Option<Option<&str>> = if status == "failed" {
        Some(Some(task.error.as_deref().unwrap_or("Remote task failed.")))
    } else if status == "completed" {
        Some(None)
    } else {
        None
    };
    let conn = db_conn(&app_handle)?;
    let updated = update_dispatch_fields(
        &conn,
        &dispatch.id,
        Some(status),
        None,
        None,
        error_update,
        now,
    )?;
    let _ = update_worker_status_in_conn(&conn, &worker.id, "online", Some(now), None, now);
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn
    }

    fn trigger_input(repo_dir: &str) -> GitTriggerInput {
        GitTriggerInput {
            name: String::new(),
            repo_dir: repo_dir.to_string(),
            event: "push".to_string(),
            branch_pattern: "main".to_string(),
            prompt: "Review the latest commit".to_string(),
            crew_id: None,
            team_id: None,
            enabled: None,
        }
    }

    fn worker_fields(name: &str, kind: &str, base_url: &str) -> NormalizedWorker {
        validate_worker_fields(name, kind, base_url, &["tasks".to_string()]).unwrap()
    }

    fn sample_bot() -> BotProfile {
        BotProfile {
            id: "bot-local-1".into(),
            name: "Release Bot".into(),
            persona: "Ship releases carefully.".into(),
            kind: "general".into(),
            provider: Some("openai".into()),
            model: Some("gpt-4o".into()),
            effort: None,
            variant: None,
            fallback_models: Vec::new(),
            dir: "C:/work/release".into(),
            thread_id: Some("thread-private".into()),
            max_turns: None,
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 2,
            last_run_at_ms: None,
            avatar: "nova-idle".into(),
            memory_enabled: true,
            memory_notes: "private memory note".into(),
            permission_level: "edits".into(),
            allowed_tools: vec!["view_file".into()],
            denied_tools: vec!["shell".into()],
        }
    }

    #[test]
    fn schema_creates_all_runtime_tables() {
        let conn = memory_conn();
        for table in [
            "cloud_workers",
            "git_triggers",
            "git_trigger_runs",
            "cloud_dispatches",
        ] {
            let exists: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing table {table}");
        }
        let columns = |table: &str| -> Vec<String> {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
            rows.map(|row| row.unwrap()).collect()
        };
        assert!(columns("cloud_workers").contains(&"auth_secret_key".to_string()));
        assert!(columns("cloud_workers").contains(&"capabilities_json".to_string()));
        assert!(columns("git_triggers").contains(&"branch_pattern".to_string()));
        assert!(columns("git_triggers").contains(&"fire_count".to_string()));
        assert!(columns("git_trigger_runs").contains(&"session_id".to_string()));
        assert!(columns("cloud_dispatches").contains(&"remote_id".to_string()));
        // Idempotent re-run keeps data.
        ensure_schema(&conn).unwrap();
    }

    #[test]
    fn git_event_matches_exact_wildcards_alternatives_and_any() {
        assert!(git_event_matches("any", "main", "refs/heads/main"));
        assert!(git_event_matches("any", "*", "refs/tags/v1.2.3"));
        assert!(git_event_matches(
            "*",
            "release/*",
            "refs/heads/release/1.0"
        ));
        assert!(git_event_matches("push", "main", "refs/heads/main"));
        assert!(git_event_matches(
            "push",
            "refs/heads/main",
            "refs/heads/main"
        ));
        assert!(git_event_matches("branch", "main", "refs/heads/main"));
        assert!(git_event_matches("tag", "v*", "refs/tags/v2.0"));
        assert!(git_event_matches("tag", "v*", "v2.0"));
        assert!(git_event_matches("pr", "*", "refs/pull/42/head"));
        assert!(git_event_matches("pr", "main", "main"));
        assert!(git_event_matches("push|tag", "main,v*", "refs/tags/v1"));
        assert!(git_event_matches(
            "push,tag",
            "main|release/*",
            "refs/heads/release/2"
        ));
        assert!(!git_event_matches("push", "main", "refs/heads/develop"));
        assert!(!git_event_matches("tag", "*", "refs/heads/main"));
        assert!(!git_event_matches("branch", "*", "refs/tags/v1"));
        assert!(!git_event_matches(
            "push",
            "release/*",
            "refs/heads/feature/x"
        ));
        assert!(!git_event_matches("push", "main", ""));
        assert!(!git_event_matches("", "main", "refs/heads/main"));
        assert!(!git_event_matches("unknown", "main", "refs/heads/main"));
    }

    #[test]
    fn event_selector_and_branch_pattern_helpers() {
        assert!(event_selector_matches("push", "push"));
        assert!(event_selector_matches("PUSH", "push"));
        assert!(event_selector_matches("any", "tag"));
        assert!(event_selector_matches("*", "branch"));
        assert!(event_selector_matches("push|tag", "tag"));
        assert!(event_selector_matches("push,tag", "push"));
        assert!(event_selector_matches("pr", "pull_request"));
        assert!(!event_selector_matches("push", "tag"));
        assert!(!event_selector_matches("", "push"));
        assert!(!event_selector_matches("push", "nonsense"));
        assert!(branch_pattern_matches("*", "refs/heads/main"));
        assert!(branch_pattern_matches("", "refs/heads/main"));
        assert!(branch_pattern_matches("main", "refs/heads/main"));
        assert!(branch_pattern_matches("refs/heads/main", "refs/heads/main"));
        assert!(branch_pattern_matches("release/*", "refs/heads/release/v1"));
        assert!(branch_pattern_matches("main,develop", "refs/heads/develop"));
        assert!(branch_pattern_matches(
            "main|release/*",
            "refs/heads/release/1"
        ));
        assert!(!branch_pattern_matches("main", "refs/heads/maintenance"));
        assert!(!branch_pattern_matches("*", "   "));
    }

    #[test]
    fn git_trigger_crud_validation_and_filtering() {
        let conn = memory_conn();
        let created = create_trigger_in_conn(&conn, trigger_input("C:/repo/"), 100).unwrap();
        assert_eq!(created.repo_dir, "C:/repo");
        assert_eq!(created.event, "push");
        assert_eq!(created.branch_pattern, "main");
        assert!(created.enabled);
        assert_eq!(created.fire_count, 0);
        assert_eq!(created.name, "Review the latest commit");
        assert!(created.crew_id.is_none());

        let mut input = trigger_input("C:/repo");
        input.name = "Tag watcher".to_string();
        input.event = "tag".to_string();
        input.branch_pattern = "v*".to_string();
        input.crew_id = Some("release-bot".to_string());
        input.team_id = Some("  ".to_string());
        input.enabled = Some(false);
        let second = create_trigger_in_conn(&conn, input, 200).unwrap();
        assert_eq!(second.name, "Tag watcher");
        assert_eq!(second.event, "tag");
        assert_eq!(second.crew_id.as_deref(), Some("release-bot"));
        assert_eq!(second.team_id, None);
        assert!(!second.enabled);

        let all = list_triggers_in_conn(&conn, None).unwrap();
        assert_eq!(all.len(), 2);
        let filtered = list_triggers_in_conn(&conn, Some("C:/repo/")).unwrap();
        assert_eq!(filtered.len(), 2);
        assert!(list_triggers_in_conn(&conn, Some("C:/other"))
            .unwrap()
            .is_empty());

        let updated = update_trigger_in_conn(
            &conn,
            &created.id,
            GitTriggerPatch {
                name: Some("Main watcher".to_string()),
                event: Some("any".to_string()),
                branch_pattern: Some("main|release/*".to_string()),
                crew_id: Some("bot-1".to_string()),
                enabled: Some(true),
                ..Default::default()
            },
            300,
        )
        .unwrap();
        assert_eq!(updated.name, "Main watcher");
        assert_eq!(updated.event, "any");
        assert_eq!(updated.crew_id.as_deref(), Some("bot-1"));
        assert_eq!(updated.updated_at_ms, 300);
        assert_eq!(updated.created_at_ms, 100);

        // Empty string clears optional links.
        let cleared = update_trigger_in_conn(
            &conn,
            &created.id,
            GitTriggerPatch {
                crew_id: Some(String::new()),
                team_id: Some(String::new()),
                ..Default::default()
            },
            301,
        )
        .unwrap();
        assert_eq!(cleared.crew_id, None);
        assert_eq!(cleared.team_id, None);

        // Validation failures.
        let mut bad = trigger_input("C:/repo");
        bad.event = "deploy".to_string();
        assert!(create_trigger_in_conn(&conn, bad, 400).is_err());
        let mut bad = trigger_input("C:/repo");
        bad.prompt = "   ".to_string();
        assert!(create_trigger_in_conn(&conn, bad, 401).is_err());
        let mut bad = trigger_input("   ");
        bad.repo_dir = "   ".to_string();
        assert!(create_trigger_in_conn(&conn, bad, 402).is_err());
        assert!(update_trigger_in_conn(&conn, "missing", GitTriggerPatch::default(), 403).is_err());

        assert!(delete_trigger_in_conn(&conn, &created.id).unwrap());
        assert!(!delete_trigger_in_conn(&conn, &created.id).unwrap());
        assert_eq!(list_triggers_in_conn(&conn, None).unwrap().len(), 1);
    }

    #[test]
    fn git_trigger_matching_uses_event_and_branch_pattern() {
        let mut trigger = GitTrigger {
            id: "gt-1".into(),
            name: "Deploy watcher".into(),
            repo_dir: "C:/repo".into(),
            event: "push|tag".into(),
            branch_pattern: "release/*,v*".into(),
            prompt: "Ship it".into(),
            crew_id: None,
            team_id: None,
            enabled: true,
            last_fired_at_ms: None,
            fire_count: 0,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        assert!(git_trigger_matches(
            &trigger,
            "push",
            "refs/heads/release/1.2"
        ));
        assert!(git_trigger_matches(&trigger, "tag", "refs/tags/v2"));
        assert!(!git_trigger_matches(
            &trigger,
            "pr",
            "refs/heads/release/1.2"
        ));
        assert!(!git_trigger_matches(&trigger, "push", "refs/heads/main"));
        trigger.event = "any".into();
        trigger.branch_pattern = "*".into();
        assert!(git_trigger_matches(&trigger, "pr", "main"));
    }

    #[test]
    fn git_trigger_runs_dedupe_and_retention_are_bounded() {
        let conn = memory_conn();
        let trigger = create_trigger_in_conn(&conn, trigger_input("C:/repo"), 100).unwrap();

        let fired = record_trigger_run_in_conn(
            &conn,
            &trigger.id,
            "push",
            "refs/heads/main",
            "fired",
            Some("ok"),
            Some("sess-1"),
            1_000,
        )
        .unwrap();
        assert_eq!(fired.status, "fired");
        assert_eq!(fired.session_id.as_deref(), Some("sess-1"));
        mark_trigger_attempt_in_conn(&conn, &trigger.id, 1_000, true).unwrap();
        assert!(recent_duplicate_fired_in_conn(
            &conn,
            &trigger.id,
            "push",
            "refs/heads/main",
            2_000,
            GIT_TRIGGER_DEDUPE_WINDOW_MS
        )
        .unwrap());
        assert!(!recent_duplicate_fired_in_conn(
            &conn,
            &trigger.id,
            "push",
            "refs/heads/other",
            2_000,
            GIT_TRIGGER_DEDUPE_WINDOW_MS
        )
        .unwrap());
        assert!(!recent_duplicate_fired_in_conn(
            &conn,
            &trigger.id,
            "push",
            "refs/heads/main",
            10_000,
            GIT_TRIGGER_DEDUPE_WINDOW_MS
        )
        .unwrap());

        let skipped = record_trigger_run_in_conn(
            &conn,
            &trigger.id,
            "push",
            "refs/heads/main",
            "skipped",
            Some("duplicate"),
            None,
            2_000,
        )
        .unwrap();
        assert_eq!(skipped.status, "skipped");

        let failed = record_trigger_run_in_conn(
            &conn,
            &trigger.id,
            "push",
            "refs/heads/other",
            "failed",
            Some("boom"),
            None,
            3_000,
        )
        .unwrap();
        assert_eq!(failed.status, "failed");
        mark_trigger_attempt_in_conn(&conn, &trigger.id, 3_000, false).unwrap();
        let updated = get_trigger_in_conn(&conn, &trigger.id).unwrap().unwrap();
        assert_eq!(updated.fire_count, 1);
        assert_eq!(updated.last_fired_at_ms, Some(3_000));

        assert!(record_trigger_run_in_conn(
            &conn,
            &trigger.id,
            "push",
            "refs/heads/main",
            "bogus",
            None,
            None,
            4_000
        )
        .is_err());

        // Bounded retention: insert more than MAX_GIT_TRIGGER_RUNS rows.
        for index in 0..(MAX_GIT_TRIGGER_RUNS + 25) {
            record_trigger_run_in_conn(
                &conn,
                &trigger.id,
                "push",
                "refs/heads/bulk",
                "skipped",
                Some("bulk"),
                None,
                10_000 + index as i64,
            )
            .unwrap();
        }
        let count: i64 = conn
            .query_row("SELECT count(*) FROM git_trigger_runs", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count as usize, MAX_GIT_TRIGGER_RUNS);
        let runs = list_trigger_runs_in_conn(&conn, Some(&trigger.id), 5).unwrap();
        assert_eq!(runs.len(), 5);
        assert!(runs[0].created_at_ms > runs[4].created_at_ms);
    }

    #[test]
    fn hook_script_is_marked_and_install_never_overwrites() {
        let script = git_trigger_hook_script();
        assert!(script.starts_with("#!/bin/sh"));
        assert!(script.contains(HOOK_MARKER));
        assert!(script.contains("HARU_CLOUD_RUNTIME_HOOK_URL"));
        assert!(script.contains("refs/heads/"));
        assert!(!script.contains("token"));

        let root = std::env::temp_dir().join(format!("haru-cloud-hook-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let repo_str = repo.to_string_lossy().to_string();
        let installed = install_git_hook_in_dir(&repo_str).unwrap();
        let hook_path = repo.join(".git").join("hooks").join("post-commit");
        assert_eq!(std::path::PathBuf::from(&installed), hook_path);
        let content = std::fs::read_to_string(&hook_path).unwrap();
        assert!(content.contains(HOOK_MARKER));

        // Second install refuses to overwrite and leaves content unchanged.
        let again = install_git_hook_in_dir(&repo_str);
        assert!(again.is_err());
        assert!(again.unwrap_err().contains("refusing to overwrite"));
        assert_eq!(std::fs::read_to_string(&hook_path).unwrap(), content);

        // Pre-existing user hook is never overwritten.
        let repo2 = root.join("repo2");
        std::fs::create_dir_all(repo2.join(".git").join("hooks")).unwrap();
        let user_hook = repo2.join(".git").join("hooks").join("post-commit");
        std::fs::write(&user_hook, "#!/bin/sh\necho custom\n").unwrap();
        let refused = install_git_hook_in_dir(&repo2.to_string_lossy());
        assert!(refused.is_err());
        assert_eq!(
            std::fs::read_to_string(&user_hook).unwrap(),
            "#!/bin/sh\necho custom\n"
        );

        // Not a git repository.
        let plain = root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(install_git_hook_in_dir(&plain.to_string_lossy()).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn url_and_worker_field_validation() {
        assert_eq!(
            validate_base_url("  https://crew.example.com/  ").unwrap(),
            "https://crew.example.com"
        );
        assert_eq!(
            validate_base_url("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        for bad in [
            "",
            "crew.example.com",
            "ftp://crew.example.com",
            "http://user:pass@crew.example.com",
            "http://crew.example.com/?x=1",
            "http://crew.example.com/#frag",
            "http://crew.example.com/a b",
        ] {
            assert!(validate_base_url(bad).is_err(), "expected invalid: {bad}");
        }

        let fields = validate_worker_fields(
            "  Release Crew ",
            "Crew",
            "https://crew.example.com/",
            &[
                " tasks ".to_string(),
                String::new(),
                "tasks".to_string(),
                "deploy".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(fields.name, "Release Crew");
        assert_eq!(fields.kind, "crew");
        assert_eq!(fields.base_url, "https://crew.example.com");
        assert_eq!(fields.capabilities, vec!["tasks", "deploy"]);

        // SSH workers accept an empty base URL reference, other kinds do not.
        let ssh = validate_worker_fields("Box", "ssh", "", &[]).unwrap();
        assert_eq!(ssh.kind, "ssh");
        assert_eq!(ssh.base_url, "");
        assert!(validate_worker_fields("Box", "crew", "", &[]).is_err());
        assert!(validate_worker_fields("", "crew", "http://x", &[]).is_err());
        assert!(validate_worker_fields("Box", "bogus", "http://x", &[]).is_err());

        assert!(validate_token("ok-token").is_ok());
        assert!(validate_token("bad\ntoken").is_err());
    }

    #[test]
    fn secret_key_is_environment_style_and_never_the_token() {
        let key = secret_key_for_worker("cw-1234-ABCD");
        assert_eq!(key, "cloud_worker_cw_1234_abcd_token");
        assert!(key.starts_with("cloud_worker_"));
        assert!(key.ends_with("_token"));
        assert!(key
            .chars()
            .next()
            .map(|c| c.is_ascii_alphabetic())
            .unwrap_or(false));
        assert!(key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let redacted = redact_secret("error with super-secret-token inside", "super-secret-token");
        assert!(!redacted.contains("super-secret-token"));
        assert!(redacted.contains("[redacted]"));
    }

    #[test]
    fn cloud_worker_crud_status_and_secret_reference() {
        let conn = memory_conn();
        let fields = worker_fields("Prod Crew", "crew", "https://crew.example.com/");
        let secret_key = secret_key_for_worker("cw-1");
        let created =
            insert_worker_in_conn(&conn, "cw-1", &fields, Some(&secret_key), 100).unwrap();
        assert_eq!(created.id, "cw-1");
        assert_eq!(created.kind, "crew");
        assert_eq!(created.base_url, "https://crew.example.com");
        assert_eq!(
            created.auth_secret_key.as_deref(),
            Some(secret_key.as_str())
        );
        assert_eq!(created.capabilities, vec!["tasks"]);
        assert_eq!(created.status, "unknown");
        assert_eq!(created.created_at_ms, 100);
        // Serialized worker carries the secret-store key name, never a raw token.
        let serialized = serde_json::to_string(&created).unwrap();
        assert!(serialized.contains(&secret_key));
        assert!(!serialized.contains("super-secret-token"));

        let updated = update_worker_in_conn(
            &conn,
            "cw-1",
            &worker_fields("Prod Crew 2", "custom", "https://custom.example.com"),
            Some(Some("cloud_worker_cw_1_token".to_string())),
            200,
        )
        .unwrap();
        assert_eq!(updated.name, "Prod Crew 2");
        assert_eq!(updated.kind, "custom");
        assert_eq!(updated.base_url, "https://custom.example.com");
        assert_eq!(
            updated.auth_secret_key.as_deref(),
            Some("cloud_worker_cw_1_token")
        );
        // Endpoint change resets health state.
        assert_eq!(updated.status, "unknown");
        assert_eq!(updated.updated_at_ms, 200);

        let online =
            update_worker_status_in_conn(&conn, "cw-1", "online", Some(500), None, 300).unwrap();
        assert_eq!(online.status, "online");
        assert_eq!(online.last_seen_ms, Some(500));
        assert_eq!(online.last_error, None);
        // Status-only updates keep the endpoint and secret reference.
        let offline =
            update_worker_status_in_conn(&conn, "cw-1", "offline", None, Some("unreachable"), 400)
                .unwrap();
        assert_eq!(offline.status, "offline");
        assert_eq!(offline.last_seen_ms, Some(500));
        assert_eq!(offline.last_error.as_deref(), Some("unreachable"));
        assert_eq!(
            offline.auth_secret_key.as_deref(),
            Some("cloud_worker_cw_1_token")
        );

        // Clearing the secret reference leaves the worker usable without a token.
        let cleared = update_worker_in_conn(
            &conn,
            "cw-1",
            &worker_fields("Prod Crew 2", "custom", "https://custom.example.com"),
            Some(None),
            600,
        )
        .unwrap();
        assert_eq_none(&cleared.auth_secret_key);

        let second = insert_worker_in_conn(
            &conn,
            "cw-2",
            &worker_fields("Alpha Crew", "crew", "https://alpha.example.com"),
            None,
            700,
        )
        .unwrap();
        assert!(second.auth_secret_key.is_none());
        let list = list_workers_in_conn(&conn).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "cw-2");

        assert!(delete_worker_in_conn(&conn, "cw-1").unwrap());
        assert!(!delete_worker_in_conn(&conn, "cw-1").unwrap());
        assert_eq!(list_workers_in_conn(&conn).unwrap().len(), 1);
    }

    fn assert_eq_none(value: &Option<String>) {
        assert!(value.is_none(), "expected None, got {value:?}");
    }

    #[test]
    fn dispatch_validation_rows_and_retention() {
        assert_eq!(
            validate_dispatch_prompt("  fix the bug  ").unwrap(),
            "fix the bug"
        );
        assert!(validate_dispatch_prompt("").is_err());
        assert!(validate_dispatch_prompt("   ").is_err());
        let huge = "x".repeat(MAX_DISPATCH_PROMPT_BYTES + 1);
        assert!(validate_dispatch_prompt(&huge).is_err());
        assert!(ensure_dispatch_supported("crew").is_ok());
        for kind in ["haru_server", "ssh", "custom"] {
            let message = ensure_dispatch_supported(kind).unwrap_err();
            assert!(message.contains("not supported"), "{kind}: {message}");
            assert!(!message.contains("token"));
        }

        let conn = memory_conn();
        let created = insert_dispatch_in_conn(
            &conn,
            "cd-1",
            "cw-1",
            "crew_task",
            Some("bot-1"),
            Some("agent-1"),
            Some("do the thing"),
            "sent",
            Some("task-9"),
            None,
            100,
        )
        .unwrap();
        assert_eq!(created.status, "sent");
        assert_eq!(created.remote_id.as_deref(), Some("task-9"));
        let queued = insert_dispatch_in_conn(
            &conn,
            "cd-2",
            "cw-2",
            "bot_deploy",
            Some("bot-2"),
            None,
            None,
            "queued",
            None,
            None,
            200,
        )
        .unwrap();
        assert_eq!(queued.kind, "bot_deploy");
        assert!(insert_dispatch_in_conn(
            &conn, "cd-bad", "cw-1", "unknown", None, None, None, "queued", None, None, 201
        )
        .is_err());
        assert!(insert_dispatch_in_conn(
            &conn,
            "cd-bad2",
            "cw-1",
            "crew_task",
            None,
            None,
            None,
            "bogus",
            None,
            None,
            202
        )
        .is_err());

        let updated = update_dispatch_fields(
            &conn,
            "cd-2",
            Some("sent"),
            Some(Some("agent-2")),
            Some(Some("agent-2")),
            Some(None),
            300,
        )
        .unwrap();
        assert_eq!(updated.status, "sent");
        assert_eq!(updated.crew_id.as_deref(), Some("agent-2"));
        assert_eq!(updated.remote_id.as_deref(), Some("agent-2"));
        assert_eq!(updated.updated_at_ms, 300);

        let failed = update_dispatch_fields(
            &conn,
            "cd-1",
            Some("failed"),
            None,
            None,
            Some(Some("boom")),
            400,
        )
        .unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.error.as_deref(), Some("boom"));

        let by_worker = list_dispatches_in_conn(&conn, Some("cw-1"), 10).unwrap();
        assert_eq!(by_worker.len(), 1);
        assert_eq!(by_worker[0].id, "cd-1");

        // Bounded retention.
        for index in 0..(MAX_CLOUD_DISPATCHES + 15) {
            insert_dispatch_in_conn(
                &conn,
                &format!("cd-bulk-{index}"),
                "cw-bulk",
                "health_check",
                None,
                None,
                None,
                "completed",
                None,
                None,
                10_000 + index as i64,
            )
            .unwrap();
        }
        let count: i64 = conn
            .query_row("SELECT count(*) FROM cloud_dispatches", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count as usize, MAX_CLOUD_DISPATCHES);
        let newest = list_dispatches_in_conn(&conn, Some("cw-bulk"), 1).unwrap();
        assert_eq!(newest.len(), 1);
        assert_eq!(newest[0].id, "cd-bulk-1014");

        assert_eq!(map_remote_task_status("running"), Some("running"));
        assert_eq!(map_remote_task_status("succeeded"), Some("completed"));
        assert_eq!(map_remote_task_status("aborted"), Some("failed"));
        assert_eq!(map_remote_task_status("mystery"), None);
        assert_eq!(
            health_url("https://crew.example.com/"),
            "https://crew.example.com/health"
        );
    }

    #[test]
    fn crew_profile_sync_sends_only_public_fields() {
        let bot = sample_bot();
        let draft = sync_draft_from_profile(&bot);
        let draft_value = serde_json::to_value(&draft).unwrap();
        assert_eq!(draft_value["name"], "Release Bot");
        assert_eq!(draft_value["description"], "Ship releases carefully.");
        assert_eq!(draft_value["system_prompt"], "Ship releases carefully.");
        assert_eq!(draft_value["provider"], "openai");
        assert_eq!(draft_value["model"], "gpt-4o");
        assert_eq!(draft_value["cwd"], "C:/work/release");
        let draft_text = draft_value.to_string();
        for forbidden in [
            "memory_notes",
            "allowed_tools",
            "denied_tools",
            "avatar",
            "thread_id",
            "session_id",
            "private memory note",
            "thread-private",
            "token",
        ] {
            assert!(
                !draft_text.contains(forbidden),
                "draft leaked {forbidden}: {draft_text}"
            );
        }

        let patch = sync_patch_from_profile(&bot);
        let patch_value = serde_json::to_value(&patch).unwrap();
        assert_eq!(patch_value["name"], "Release Bot");
        assert_eq!(patch_value["system_prompt"], "Ship releases carefully.");
        assert!(patch_value.get("status").is_none());
        let patch_text = patch_value.to_string();
        assert!(!patch_text.contains("thread_id"));
        assert!(!patch_text.contains("private memory note"));

        let mut cleared = sample_bot();
        cleared.provider = None;
        cleared.model = Some("  ".into());
        let patch_value = serde_json::to_value(&sync_patch_from_profile(&cleared)).unwrap();
        assert_eq!(patch_value["provider"], "");
        assert_eq!(patch_value["model"], "");

        let agents = vec![
            CrewAgent {
                id: "agent-other".into(),
                name: "release bot".into(),
                ..Default::default()
            },
            CrewAgent {
                id: "bot-local-1".into(),
                name: "Something Else".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            match_remote_agent(&agents, &bot).map(|agent| agent.id.as_str()),
            Some("bot-local-1")
        );
        let agents = vec![CrewAgent {
            id: "agent-other".into(),
            name: "  RELEASE BOT ".into(),
            ..Default::default()
        }];
        assert_eq!(
            match_remote_agent(&agents, &bot).map(|agent| agent.id.as_str()),
            Some("agent-other")
        );
        assert!(match_remote_agent(&[], &bot).is_none());
    }
}
