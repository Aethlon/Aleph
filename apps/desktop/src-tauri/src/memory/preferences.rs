//! User-preference memory: a typed record on top of the existing key/value
//! memory store (`pilot_memory` + `knowledge_facts` + `memory_embeddings`).
//!
//! # Why this is not a third store
//!
//! A preference is an ordinary memory item with a reserved key namespace
//! (`preference:<scope>:<scope_id>:<kind>`), written through the same
//! `db::chat::write_memory_item` path as `save_memory_item`. It is therefore
//! visible to every existing reader for free: `memory_search` (through
//! `knowledge_facts`), the Knowledge view, the derived RAG index and the
//! `search_memory` command. No new table, no new database, and the code-aware
//! `vanta_memory` store is deliberately not involved (AGENTS.md: the two
//! stores stay separate).
//!
//! # Scope
//!
//! `scope` is part of the record and of the key:
//!
//! * `user` - the preference follows the person; `scope_id` is `user`.
//! * `project` - the preference belongs to one checkout; `scope_id` is the
//!   project id (`hash_path` of the project root, the same id the ARK memory
//!   layers use). A project-scoped record is only returned for its own
//!   `scope_id`, so a checkout can never recall another checkout's preference.
//!
//! The store itself is the project memory database, which is per project, so
//! project isolation holds at the file boundary *and* at the filter boundary.
//!
//! # Upsert
//!
//! The key is derived from `(scope, scope_id, kind)`, so remembering the same
//! kind twice updates the row (value, source, confidence, updated_at) instead
//! of appending a duplicate. `created_at` is preserved by `upsert_fact`.
//!
//! # Prompt safety
//!
//! [`render_prompt_line`] caps the section at [`MAX_PROMPT_PREFERENCES`],
//! flattens values to one line, and drops values that look like credentials -
//! a preference is injected into every run, so it must never be a secret
//! carrier.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::memory::knowledge;

/// Reserved key namespace. Everything below it is addressed by this module.
pub const PREFERENCE_KEY_PREFIX: &str = "preference:";
/// Most preferences one prompt section carries.
pub const MAX_PROMPT_PREFERENCES: usize = 12;
/// Longest stored preference value.
pub const MAX_VALUE_CHARS: usize = 500;
/// Longest stored provenance label.
pub const MAX_SOURCE_CHARS: usize = 120;
/// Candidate rows one listing reads before filtering.
const SCAN_MAX: usize = 256;
/// Prompt fragment for one value: short enough to stay a compact line.
const MAX_PROMPT_VALUE_CHARS: usize = 160;
const DEFAULT_SOURCE: &str = "agent";
const DEFAULT_CONFIDENCE: f32 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferenceKind {
    Font,
    DesignTokens,
    TechStack,
    Style,
    Workflow,
    Other,
}

impl PreferenceKind {
    pub const ALL: [PreferenceKind; 6] = [
        PreferenceKind::Font,
        PreferenceKind::DesignTokens,
        PreferenceKind::TechStack,
        PreferenceKind::Style,
        PreferenceKind::Workflow,
        PreferenceKind::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PreferenceKind::Font => "font",
            PreferenceKind::DesignTokens => "design_tokens",
            PreferenceKind::TechStack => "tech_stack",
            PreferenceKind::Style => "style",
            PreferenceKind::Workflow => "workflow",
            PreferenceKind::Other => "other",
        }
    }

    /// Parse a stored kind, accepting the aliases an agent is likely to use.
    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_lowercase().replace(['-', ' '], "_");
        match normalized.as_str() {
            "font" | "fonts" | "typography" | "typeface" => Some(PreferenceKind::Font),
            "design_tokens" | "tokens" | "design_token" | "theme" | "palette" => {
                Some(PreferenceKind::DesignTokens)
            }
            "tech_stack" | "stack" | "languages" | "framework" | "frameworks" => {
                Some(PreferenceKind::TechStack)
            }
            "style" | "styles" | "tone" | "aesthetic" => Some(PreferenceKind::Style),
            "workflow" | "process" | "workflows" => Some(PreferenceKind::Workflow),
            "other" | "misc" => Some(PreferenceKind::Other),
            _ => None,
        }
    }

    /// Order used in the prompt line: the concrete, most-reused kinds first.
    fn prompt_rank(self) -> u8 {
        match self {
            PreferenceKind::Font => 0,
            PreferenceKind::DesignTokens => 1,
            PreferenceKind::TechStack => 2,
            PreferenceKind::Style => 3,
            PreferenceKind::Workflow => 4,
            PreferenceKind::Other => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferenceScope {
    User,
    Project,
}

impl PreferenceScope {
    pub fn as_str(self) -> &'static str {
        match self {
            PreferenceScope::User => "user",
            PreferenceScope::Project => "project",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "user" | "global" => Some(PreferenceScope::User),
            "project" | "repo" | "workspace" => Some(PreferenceScope::Project),
            _ => None,
        }
    }
}

/// One typed preference record. `updated_at` is the store's timestamp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preference {
    pub kind: PreferenceKind,
    pub value: String,
    pub scope: PreferenceScope,
    /// `user` for user scope, the project id for project scope.
    pub scope_id: String,
    pub source: String,
    pub confidence: f32,
    pub updated_at: i64,
}

impl Preference {
    /// Canonical storage key for this record.
    pub fn key(&self) -> String {
        preference_key(self.scope, &self.scope_id, self.kind)
    }
}

/// What a caller wants remembered. Defaults are safe: user scope, agent
/// source, default confidence.
#[derive(Debug, Clone)]
pub struct PreferenceInput {
    pub kind: PreferenceKind,
    pub value: String,
    pub scope: PreferenceScope,
    pub scope_id: Option<String>,
    pub source: Option<String>,
    pub confidence: Option<f32>,
}

impl PreferenceInput {
    pub fn new(kind: PreferenceKind, value: impl Into<String>) -> Self {
        Self {
            kind,
            value: value.into(),
            scope: PreferenceScope::User,
            scope_id: None,
            source: None,
            confidence: None,
        }
    }

    pub fn scope(mut self, scope: PreferenceScope) -> Self {
        self.scope = scope;
        self
    }

    pub fn scope_id(mut self, id: impl Into<String>) -> Self {
        self.scope_id = Some(id.into());
        self
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn confidence(mut self, confidence: f32) -> Self {
        self.confidence = Some(confidence);
        self
    }
}

/// Filter for [`list`]. The default lists everything, newest first.
#[derive(Debug, Clone, Default)]
pub struct PreferenceFilter {
    pub scope: Option<PreferenceScope>,
    /// When set, project-scoped records must belong to this project id.
    pub project_id: Option<String>,
    pub kinds: Vec<PreferenceKind>,
    pub limit: usize,
}

impl PreferenceFilter {
    /// The view a run for `project_root` gets: its own project records plus
    /// user records, capped to one prompt section.
    pub fn for_project(project_root: &str) -> Self {
        Self {
            scope: None,
            project_id: Some(crate::db::hash_path(project_root)),
            kinds: Vec::new(),
            limit: MAX_PROMPT_PREFERENCES,
        }
    }
}

/// True when a key belongs to the reserved preference namespace.
pub fn is_preference_key(key: &str) -> bool {
    key.trim().starts_with(PREFERENCE_KEY_PREFIX)
}

/// Canonical key: `preference:<scope>:<scope_id>:<kind>`.
pub fn preference_key(scope: PreferenceScope, scope_id: &str, kind: PreferenceKind) -> String {
    format!(
        "{}{}:{}:{}",
        PREFERENCE_KEY_PREFIX,
        scope.as_str(),
        scope_id,
        kind.as_str()
    )
}

/// Resolve a record's scope id. User scope is always `user`; project scope is
/// the caller's id when it supplied one, else the project's hashed id.
pub fn canonical_scope_id(
    scope: PreferenceScope,
    supplied: Option<&str>,
    project_root: &str,
) -> Result<String, String> {
    match scope {
        PreferenceScope::User => match supplied {
            None | Some("") | Some("user") => Ok("user".to_string()),
            Some(other) => Err(format!(
                "user-scoped preferences always use scope_id 'user', got {other:?}"
            )),
        },
        PreferenceScope::Project => {
            let id = supplied
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| crate::db::hash_path(project_root));
            // A project id is a hash; anything else is either a malformed key
            // or an attempt to grow the key space with arbitrary text.
            if id.len() > 64
                || !id
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == '-' || c == '_')
            {
                return Err(format!("invalid project scope id: {id:?}"));
            }
            Ok(id)
        }
    }
}

struct ParsedKey {
    scope: PreferenceScope,
    scope_id: Option<String>,
    kind: PreferenceKind,
}

/// Parse both the canonical four-part key and the three-part shorthand an
/// agent will naturally write (`preference:user:font`). The shorthand's scope
/// id is resolved by [`apply_kv_write`], which knows the project root.
fn parse_key(key: &str) -> Option<ParsedKey> {
    let rest = key.trim().strip_prefix(PREFERENCE_KEY_PREFIX)?;
    let mut parts = rest.split(':');
    let scope = PreferenceScope::parse(parts.next()?)?;
    let second = parts.next()?.trim();
    if second.is_empty() {
        return None;
    }
    match parts.next() {
        Some(kind) => {
            if parts.next().is_some() {
                return None;
            }
            Some(ParsedKey {
                scope,
                scope_id: Some(second.to_string()),
                kind: PreferenceKind::parse(kind)?,
            })
        }
        None => Some(ParsedKey {
            scope,
            scope_id: None,
            kind: PreferenceKind::parse(second)?,
        }),
    }
}

fn normalize_value(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("a preference needs a non-empty value".to_string());
    }
    if trimmed.chars().count() > MAX_VALUE_CHARS {
        return Err(format!(
            "a preference value may be at most {MAX_VALUE_CHARS} characters"
        ));
    }
    if trimmed.chars().any(|c| c == '\0') {
        return Err("a preference value may not contain NUL".to_string());
    }
    Ok(trimmed.to_string())
}

/// Heuristic credential detector for values headed into a prompt.
///
/// A preference is injected into every run, so a value that looks like a
/// token, key or password is dropped rather than rendered. This is a
/// conservative shape test, not a proof: it can only ever reject more.
pub fn looks_like_secret(value: &str) -> bool {
    let lower = value.to_lowercase();
    const MARKERS: [&str; 18] = [
        "-----begin",
        "private key",
        "api_key=",
        "api-key=",
        "apikey=",
        "secret=",
        "password=",
        "passwd=",
        "token=",
        "bearer ",
        "authorization:",
        "sk-",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "akia",
        "aws_secret_access_key",
    ];
    if MARKERS.iter().any(|marker| lower.contains(marker)) {
        return true;
    }
    // A long opaque run with mixed case and digits is a credential shape, not
    // a preference ("Inter", "Rust/Tauri + React/Vite", "var(--color-1)").
    value.split_whitespace().any(|word| {
        let cleaned: String = word
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
            .collect();
        cleaned.len() >= 32
            && cleaned.chars().any(|c| c.is_ascii_digit())
            && cleaned.chars().any(|c| c.is_ascii_uppercase())
            && cleaned.chars().any(|c| c.is_ascii_lowercase())
    })
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Remember or update one preference. Same `(scope, scope_id, kind)` updates
/// the existing record: the value is replaced, provenance and confidence are
/// merged (an explicit new value wins, an absent one keeps the old).
pub fn upsert(
    conn: &Connection,
    input: PreferenceInput,
    project_root: &str,
    now: i64,
) -> Result<Preference, String> {
    let value = normalize_value(&input.value)?;
    let scope_id = canonical_scope_id(input.scope, input.scope_id.as_deref(), project_root)?;
    let key = preference_key(input.scope, &scope_id, input.kind);
    let existing = knowledge::get_by_key(conn, &key)?;

    let requested_source = input
        .source
        .as_deref()
        .map(str::trim)
        .filter(|source| !source.is_empty())
        .map(|source| truncate_chars(source, MAX_SOURCE_CHARS));
    let (source, confidence) = match &existing {
        Some(fact) => (
            requested_source
                .or_else(|| fact.source.clone())
                .unwrap_or_else(|| DEFAULT_SOURCE.to_string()),
            input
                .confidence
                .map(|c| c.clamp(0.0, 1.0))
                .unwrap_or(fact.confidence as f32),
        ),
        None => (
            requested_source.unwrap_or_else(|| DEFAULT_SOURCE.to_string()),
            input
                .confidence
                .map(|c| c.clamp(0.0, 1.0))
                .unwrap_or(DEFAULT_CONFIDENCE),
        ),
    };

    if looks_like_secret(&value) {
        tracing::warn!(
            key = %key,
            "preference value looks like a credential; it is stored but never injected into a prompt"
        );
    }

    crate::db::chat::write_memory_item(conn, &key, &value, confidence as f64, Some(&source), now)?;

    Ok(Preference {
        kind: input.kind,
        value,
        scope: input.scope,
        scope_id,
        source,
        confidence,
        updated_at: now,
    })
}

/// List the preferences visible to `filter`, newest first per scope+kind.
pub fn list(conn: &Connection, filter: &PreferenceFilter) -> Result<Vec<Preference>, String> {
    let facts = knowledge::list_by_key_prefix(conn, PREFERENCE_KEY_PREFIX, SCAN_MAX)?;
    // `limit: 0` is the default filter's "no explicit cap", not "one row".
    let limit = if filter.limit == 0 {
        SCAN_MAX
    } else {
        filter.limit
    };
    let mut out: Vec<Preference> = Vec::new();
    let mut seen: std::collections::HashSet<(PreferenceScope, PreferenceKind)> =
        std::collections::HashSet::new();

    for fact in facts {
        let Some(parsed) = parse_key(&fact.key) else {
            continue;
        };
        let scope_id = match parsed.scope {
            PreferenceScope::User => "user".to_string(),
            PreferenceScope::Project => match parsed.scope_id {
                Some(id) => id,
                // A shorthand project key has no id; it belongs to whichever
                // project wrote it, which the filter cannot know from the key.
                None => continue,
            },
        };
        if let Some(scope) = filter.scope {
            if scope != parsed.scope {
                continue;
            }
        }
        if parsed.scope == PreferenceScope::Project {
            if let Some(project) = filter.project_id.as_deref() {
                if project != scope_id {
                    continue;
                }
            }
        }
        if !filter.kinds.is_empty() && !filter.kinds.contains(&parsed.kind) {
            continue;
        }
        if !seen.insert((parsed.scope, parsed.kind)) {
            continue;
        }
        out.push(Preference {
            kind: parsed.kind,
            value: fact.value,
            scope: parsed.scope,
            scope_id,
            source: fact.source.unwrap_or_default(),
            confidence: fact.confidence as f32,
            updated_at: fact.updated_at,
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// Forget one preference (all copies: KV record, derived index, knowledge).
/// `true` when a record existed.
pub fn forget(
    conn: &Connection,
    scope: PreferenceScope,
    kind: PreferenceKind,
    project_root: &str,
) -> Result<bool, String> {
    let scope_id = canonical_scope_id(scope, None, project_root)?;
    let key = preference_key(scope, &scope_id, kind);
    let existed = knowledge::get_by_key(conn, &key)?.is_some();
    crate::db::chat::delete_memory_item_everywhere(conn, &key)?;
    Ok(existed)
}

#[derive(Debug, Default)]
struct Envelope {
    value: String,
    source: Option<String>,
    confidence: Option<f32>,
    forget: bool,
}

/// The value written through the generic save tool is either the plain text or
/// a small JSON envelope `{ "value"|"text", "source", "confidence",
/// "forget" }`. Plain text stays the common case; the envelope carries
/// provenance without a new tool argument.
fn parse_envelope(raw: &str) -> Envelope {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Envelope {
            forget: true,
            ..Envelope::default()
        };
    }
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(trimmed) else {
        return Envelope {
            value: trimmed.to_string(),
            ..Envelope::default()
        };
    };
    if map.get("forget").and_then(|v| v.as_bool()) == Some(true) {
        return Envelope {
            forget: true,
            ..Envelope::default()
        };
    }
    let value = map
        .get("value")
        .or_else(|| map.get("text"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let source = map
        .get("source")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let confidence = map
        .get("confidence")
        .and_then(|v| v.as_f64())
        .map(|c| c as f32);
    Envelope {
        value: value.unwrap_or_else(|| trimmed.to_string()),
        source,
        confidence,
        forget: false,
    }
}

/// Apply a write that arrived through the generic memory tool
/// (`save_memory_item`) to the preference namespace: canonicalise the key,
/// merge the record, or forget it when the value is empty / `{forget:true}`.
pub fn apply_kv_write(
    conn: &Connection,
    project_root: &str,
    key: &str,
    raw_value: &str,
    now: i64,
) -> Result<(), String> {
    let parsed = parse_key(key).ok_or_else(|| {
        format!(
            "invalid preference key {key:?}: expected preference:<user|project>:<kind> \
             (optionally with an explicit scope id)"
        )
    })?;
    let scope_id = canonical_scope_id(parsed.scope, parsed.scope_id.as_deref(), project_root)?;
    let canonical = preference_key(parsed.scope, &scope_id, parsed.kind);
    let envelope = parse_envelope(raw_value);

    if envelope.forget {
        crate::db::chat::delete_memory_item_everywhere(conn, &canonical)?;
        if canonical != key {
            crate::db::chat::delete_memory_item_everywhere(conn, key)?;
        }
        return Ok(());
    }

    upsert(
        conn,
        PreferenceInput {
            kind: parsed.kind,
            value: envelope.value,
            scope: parsed.scope,
            scope_id: Some(scope_id),
            source: envelope.source,
            confidence: envelope.confidence,
        },
        project_root,
        now,
    )?;

    // A shorthand or differently-cased key must not leave a second searchable
    // copy behind: the canonical key is the only record.
    if canonical != key && is_preference_key(key) {
        crate::db::chat::delete_memory_item_everywhere(conn, key)?;
    }
    Ok(())
}

/// The compact prompt section for a set of preferences, or an empty string.
///
/// Project scope overrides user scope for the same kind (it is the more
/// specific statement), values are flattened to one line, credential-shaped
/// values are dropped, and at most [`MAX_PROMPT_PREFERENCES`] entries render.
pub fn render_prompt_line(preferences: &[Preference]) -> String {
    use std::collections::BTreeMap;

    let mut by_kind: BTreeMap<PreferenceKind, &Preference> = BTreeMap::new();
    // User first, then project: the later insert wins.
    for preference in preferences
        .iter()
        .filter(|p| p.scope == PreferenceScope::User)
    {
        by_kind.insert(preference.kind, preference);
    }
    for preference in preferences
        .iter()
        .filter(|p| p.scope == PreferenceScope::Project)
    {
        by_kind.insert(preference.kind, preference);
    }

    let mut entries: Vec<(u8, String)> = by_kind
        .into_values()
        .filter(|preference| !looks_like_secret(&preference.value))
        .map(|preference| {
            let value = truncate_chars(&one_line(&preference.value), MAX_PROMPT_VALUE_CHARS);
            (
                preference.kind.prompt_rank(),
                format!("{}={}", preference.kind.as_str(), value),
            )
        })
        .collect();
    entries.sort_by_key(|(rank, _)| *rank);
    entries.truncate(MAX_PROMPT_PREFERENCES);

    if entries.is_empty() {
        return String::new();
    }
    format!(
        "User preferences: {}",
        entries
            .into_iter()
            .map(|(_, entry)| entry)
            .collect::<Vec<_>>()
            .join("; ")
    )
}

/// Render the prompt section for one project, reading the memory store.
/// Failure degrades to no section: memory never fails a prompt.
pub fn prompt_section(conn: &Connection, project_root: &str) -> String {
    match list(conn, &PreferenceFilter::for_project(project_root)) {
        Ok(preferences) => render_prompt_line(&preferences),
        Err(_) => String::new(),
    }
}

/// [`prompt_section`] for a Tauri app handle + project directory.
pub fn prompt_section_for_dir(app_handle: &tauri::AppHandle, dir: &str) -> String {
    match crate::memory::schema::get_memory_db_connection(app_handle, dir) {
        Ok(conn) => prompt_section(&conn, dir),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        crate::db::schema::initialize_all_tables(&conn).expect("schema");
        conn
    }

    fn remember(
        conn: &Connection,
        kind: PreferenceKind,
        value: &str,
        scope: PreferenceScope,
        root: &str,
    ) -> Preference {
        upsert(
            conn,
            PreferenceInput::new(kind, value).scope(scope),
            root,
            1_000,
        )
        .expect("upsert")
    }

    #[test]
    fn upsert_merges_by_kind_and_scope_instead_of_duplicating() {
        let conn = conn();
        let first = upsert(
            &conn,
            PreferenceInput::new(PreferenceKind::Font, "Inter")
                .source("user")
                .confidence(0.6),
            "/repo",
            1_000,
        )
        .expect("first");
        let second = upsert(
            &conn,
            PreferenceInput::new(PreferenceKind::Font, "JetBrains Mono").confidence(0.9),
            "/repo",
            2_000,
        )
        .expect("second");

        assert_eq!(first.key(), second.key());
        assert_eq!(second.value, "JetBrains Mono");
        assert_eq!(
            second.source, "user",
            "an absent source keeps the existing provenance"
        );
        assert!(
            (second.confidence - 0.9).abs() < 1e-6,
            "explicit confidence wins"
        );
        assert_eq!(second.updated_at, 2_000);

        let all = list(&conn, &PreferenceFilter::default()).expect("list");
        assert_eq!(all.len(), 1, "same kind+scope is one record");
        assert_eq!(all[0].value, "JetBrains Mono");

        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM knowledge_facts WHERE key LIKE 'preference:%'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(rows, 1);
        let kv: i64 = conn
            .query_row("SELECT COUNT(*) FROM pilot_memory", [], |row| row.get(0))
            .expect("count kv");
        assert_eq!(kv, 1, "the KV mirror is updated in place too");
    }

    #[test]
    fn scopes_are_separate_and_filters_respect_them() {
        let conn = conn();
        remember(
            &conn,
            PreferenceKind::Font,
            "Inter",
            PreferenceScope::User,
            "/a",
        );
        remember(
            &conn,
            PreferenceKind::Font,
            "JetBrains Mono",
            PreferenceScope::Project,
            "/a",
        );

        let all = list(&conn, &PreferenceFilter::default()).expect("list");
        assert_eq!(all.len(), 2, "user and project are distinct records");

        let user = list(
            &conn,
            &PreferenceFilter {
                scope: Some(PreferenceScope::User),
                ..PreferenceFilter::default()
            },
        )
        .expect("user");
        assert_eq!(user.len(), 1);
        assert_eq!(user[0].value, "Inter");

        let project = list(
            &conn,
            &PreferenceFilter {
                scope: Some(PreferenceScope::Project),
                ..PreferenceFilter::default()
            },
        )
        .expect("project");
        assert_eq!(project.len(), 1);
        assert_eq!(project[0].value, "JetBrains Mono");
    }

    #[test]
    fn a_project_preference_never_leaks_into_another_project() {
        let conn = conn();
        remember(
            &conn,
            PreferenceKind::TechStack,
            "project-a uses Svelte",
            PreferenceScope::Project,
            "/project-a",
        );
        remember(
            &conn,
            PreferenceKind::TechStack,
            "user likes Rust",
            PreferenceScope::User,
            "/project-a",
        );

        let a = list(&conn, &PreferenceFilter::for_project("/project-a")).expect("a");
        assert_eq!(a.len(), 2, "project a sees its own record and the user one");

        let b = list(&conn, &PreferenceFilter::for_project("/project-b")).expect("b");
        assert_eq!(b.len(), 1, "project b sees only user-scoped memory");
        assert_eq!(b[0].value, "user likes Rust");
        assert!(
            b.iter().all(|p| p.value != "project-a uses Svelte"),
            "project a's preference must not leak into project b"
        );
        let line_b = render_prompt_line(&b);
        assert!(line_b.contains("tech_stack=user likes Rust"), "{line_b}");
        assert!(!line_b.contains("project-a"), "{line_b}");
    }

    #[test]
    fn preferences_are_searchable_by_the_memory_search_path() {
        // `memory_search` reaches the KV store through `knowledge::search_by_query`,
        // so a preference written here must be findable by value and by key.
        let conn = conn();
        upsert(
            &conn,
            PreferenceInput::new(PreferenceKind::TechStack, "Rust/Tauri + React/Vite"),
            "/repo",
            1,
        )
        .expect("upsert");

        let by_value =
            crate::memory::knowledge::search_by_query(&conn, "Tauri", 10).expect("search value");
        assert!(by_value
            .iter()
            .any(|fact| fact.value.contains("Rust/Tauri")));

        let by_key =
            crate::memory::knowledge::search_by_query(&conn, "preference", 10).expect("search key");
        assert!(
            by_key.iter().any(|fact| fact.key.contains("tech_stack")),
            "the reserved key namespace is searchable too"
        );
    }

    #[test]
    fn the_prompt_line_is_capped_deduped_and_ordered() {
        let mut preferences = Vec::new();
        for (index, kind) in PreferenceKind::ALL.iter().enumerate() {
            for copy in 0..4 {
                preferences.push(Preference {
                    kind: *kind,
                    value: format!("value-{}-{}", kind.as_str(), copy),
                    scope: PreferenceScope::User,
                    scope_id: "user".to_string(),
                    source: "user".to_string(),
                    confidence: 0.9,
                    updated_at: index as i64,
                });
            }
        }
        let line = render_prompt_line(&preferences);
        assert!(line.starts_with("User preferences: font="), "{line}");
        let entries = line
            .trim_start_matches("User preferences: ")
            .split("; ")
            .count();
        assert_eq!(
            entries,
            PreferenceKind::ALL.len().min(MAX_PROMPT_PREFERENCES),
            "one entry per kind, capped"
        );
        assert!(entries <= MAX_PROMPT_PREFERENCES);
    }

    #[test]
    fn project_scope_overrides_user_scope_in_the_prompt() {
        let preferences = vec![
            Preference {
                kind: PreferenceKind::Font,
                value: "Inter".to_string(),
                scope: PreferenceScope::User,
                scope_id: "user".to_string(),
                source: "user".to_string(),
                confidence: 0.9,
                updated_at: 2,
            },
            Preference {
                kind: PreferenceKind::Font,
                value: "JetBrains Mono".to_string(),
                scope: PreferenceScope::Project,
                scope_id: "abc".to_string(),
                source: "agent".to_string(),
                confidence: 0.8,
                updated_at: 1,
            },
        ];
        let line = render_prompt_line(&preferences);
        assert!(line.contains("font=JetBrains Mono"), "{line}");
        assert!(!line.contains("font=Inter"), "{line}");
    }

    #[test]
    fn a_secret_shaped_value_is_never_rendered() {
        let preferences = vec![Preference {
            kind: PreferenceKind::Other,
            value: "sk-abcdef0123456789ABCDEFabcdef0123456789".to_string(),
            scope: PreferenceScope::User,
            scope_id: "user".to_string(),
            source: "user".to_string(),
            confidence: 1.0,
            updated_at: 1,
        }];
        assert_eq!(render_prompt_line(&preferences), "");
        assert!(looks_like_secret("password=hunter2"));
        assert!(looks_like_secret("AKIAABCDEFGHIJKLMNOP"));
        assert!(!looks_like_secret("Inter"));
        assert!(!looks_like_secret("HARU var(--*) theme system"));
        assert!(!looks_like_secret("Rust/Tauri + React/Vite"));
    }

    #[test]
    fn forget_removes_every_copy() {
        let conn = conn();
        remember(
            &conn,
            PreferenceKind::Font,
            "Inter",
            PreferenceScope::User,
            "/a",
        );
        assert!(forget(&conn, PreferenceScope::User, PreferenceKind::Font, "/a").expect("forget"));
        assert!(
            !forget(&conn, PreferenceScope::User, PreferenceKind::Font, "/a")
                .expect("second forget")
        );

        for (table, key) in [
            ("knowledge_facts", "preference:user:user:font"),
            ("pilot_memory", "preference:user:user:font"),
        ] {
            let rows: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE key = ?1"),
                    rusqlite::params![key],
                    |row| row.get(0),
                )
                .expect("count");
            assert_eq!(rows, 0, "{table} still holds the forgotten preference");
        }
        let chunks: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memory_embeddings WHERE key = 'preference:user:user:font'",
                [],
                |row| row.get(0),
            )
            .expect("count chunks");
        assert_eq!(chunks, 0, "the derived index must be dropped too");
    }

    #[test]
    fn the_save_tool_path_canonicalises_the_key_and_supports_forget() {
        let conn = conn();
        // Shorthand, as an agent would write it.
        apply_kv_write(&conn, "/repo", "preference:user:font", "Inter", 10).expect("write");
        let stored = list(&conn, &PreferenceFilter::default()).expect("list");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].key(), "preference:user:user:font");
        let shorthand: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM knowledge_facts WHERE key = 'preference:user:font'",
                [],
                |row| row.get(0),
            )
            .expect("count shorthand");
        assert_eq!(shorthand, 0, "only the canonical key is stored");

        // JSON envelope carries provenance.
        apply_kv_write(
            &conn,
            "/repo",
            "preference:project:tech_stack",
            r#"{"value":"Rust/Tauri + React/Vite","source":"user","confidence":0.95}"#,
            20,
        )
        .expect("envelope write");
        let all = list(&conn, &PreferenceFilter::default()).expect("list");
        let project = all
            .iter()
            .find(|p| p.scope == PreferenceScope::Project)
            .expect("project record");
        assert_eq!(project.value, "Rust/Tauri + React/Vite");
        assert_eq!(project.source, "user");
        assert!((project.confidence - 0.95).abs() < 1e-6);

        // Forget through the same tool: an empty value.
        apply_kv_write(&conn, "/repo", "preference:user:font", "", 30).expect("forget");
        let remaining = list(&conn, &PreferenceFilter::default()).expect("list");
        assert_eq!(remaining.len(), 1, "only the project preference remains");
    }

    #[test]
    fn invalid_keys_and_values_are_refused() {
        let conn = conn();
        assert!(apply_kv_write(&conn, "/repo", "preference:user:nonsense", "x", 1).is_err());
        assert!(apply_kv_write(&conn, "/repo", "preference:galaxy:font", "x", 1).is_err());
        assert!(
            apply_kv_write(&conn, "/repo", "preference:user:font", "   ", 1).is_ok(),
            "empty is forget, not a validation error"
        );
        let long = "x".repeat(MAX_VALUE_CHARS + 1);
        assert!(upsert(
            &conn,
            PreferenceInput::new(PreferenceKind::Style, long),
            "/repo",
            1
        )
        .is_err());
        assert!(upsert(
            &conn,
            PreferenceInput::new(PreferenceKind::Style, ""),
            "/repo",
            1
        )
        .is_err());
    }

    #[test]
    fn preferences_persist_across_a_restart() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let base = std::env::temp_dir().join(format!(
            "haru-pref-restart-{}-{}",
            std::process::id(),
            unique
        ));
        std::fs::create_dir_all(&base).expect("temp dir");
        let path = base.join("haru.db");

        {
            let conn = Connection::open(&path).expect("open");
            crate::db::schema::initialize_all_tables(&conn).expect("schema");
            upsert(
                &conn,
                PreferenceInput::new(PreferenceKind::Font, "Inter").source("user"),
                "/repo",
                1_000,
            )
            .expect("write");
        }

        let conn = Connection::open(&path).expect("reopen");
        let restored = list(&conn, &PreferenceFilter::default()).expect("list");
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].value, "Inter");
        assert_eq!(restored[0].source, "user");
        assert_eq!(
            render_prompt_line(&restored),
            "User preferences: font=Inter"
        );
        drop(conn);
        let _ = std::fs::remove_dir_all(&base);
    }
}
