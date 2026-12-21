//! ARK memory layers: L1 working (RAM), L2 persistent local (SQLite), L3
//! repository intelligence (Vanta).
//!
//! The three layers answer different questions and are deliberately not
//! merged:
//!
//! * **L1 working** is the current run's hot set. It is bounded by entries and
//!   tokens, lives only in memory, and is never the authority for anything.
//! * **L2 persistent** is durable local knowledge with provenance, scope,
//!   validity, a content hash and corroboration. It reuses the project database
//!   and adds one table, created by this module (see
//!   [`ensure_memory_layer_tables`]) - never by editing the central schema.
//! * **L3 repository intelligence** is Vanta's code-aware memory
//!   (`vanta_memories`), read through the existing recall API. It stays the
//!   owner of repo/symbol-linked knowledge; L2 does not copy it.
//!
//! The internal API ([`LayeredMemory`]) exposes remember / recall / search /
//! update / forget / inspect so native and MCP tools can be layered on later
//! without a new server today.
//!
//! # Boundaries that are enforced, not documented
//!
//! * Learned memory can never overwrite security rules, project guidelines or
//!   the system prompt: those kinds are refused at the write boundary
//!   ([`is_protected_kind`]), and the context compiler keeps memory in its own
//!   source slot.
//! * Project-scoped records are filtered by a hash of the project root on
//!   every read, so one checkout cannot recall another's repo memory. User
//!   scope is the one deliberate exception.
//! * Nothing here deletes rows or vacuums. `forget` retracts, consolidation
//!   supersedes, expiry is a status.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet, VecDeque};

pub const MEMORY_LAYER_SCHEMA_VERSION: u32 = 1;
pub const MAX_RECORD_CHARS: usize = 8_000;
pub const DEFAULT_L1_CAPACITY: usize = 32;
pub const DEFAULT_L1_TOKENS: usize = 4_000;
/// Candidate rows one search will decrypt and rank.
pub const SEARCH_SCAN_MAX: usize = 400;

/// Kinds that belong to the authority layer (instructions, policy, security).
/// Learned memory may discuss them, but it may not write them.
pub const PROTECTED_KINDS: &[&str] = &[
    "system_prompt",
    "security_rule",
    "project_guideline",
    "instructions",
    "policy",
    "permission_rule",
];

pub fn is_protected_kind(kind: &str) -> bool {
    let normalized = kind.trim().to_lowercase().replace([' ', '-'], "_");
    PROTECTED_KINDS.iter().any(|protected| {
        normalized == *protected || normalized.starts_with(&format!("{}_", protected))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryError {
    /// The write would create authority-layer content from learned memory.
    Protected(String),
    Invalid(String),
    NotFound(String),
    Storage(String),
    Unavailable(String),
}

impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemoryError::Protected(kind) => {
                write!(f, "memory kind is protected and cannot be learned: {kind}")
            }
            MemoryError::Invalid(message) => write!(f, "invalid memory: {message}"),
            MemoryError::NotFound(id) => write!(f, "memory not found: {id}"),
            MemoryError::Storage(message) => write!(f, "memory storage failed: {message}"),
            MemoryError::Unavailable(message) => write!(f, "memory layer unavailable: {message}"),
        }
    }
}

impl std::error::Error for MemoryError {}

pub type MemoryResult<T> = Result<T, MemoryError>;

fn storage(error: impl std::fmt::Display) -> MemoryError {
    MemoryError::Storage(error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLayer {
    Working,
    Persistent,
    Repository,
}

impl MemoryLayer {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryLayer::Working => "working",
            MemoryLayer::Persistent => "persistent",
            MemoryLayer::Repository => "repository",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            MemoryLayer::Working => "l1",
            MemoryLayer::Persistent => "l2",
            MemoryLayer::Repository => "l3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Session,
    Repo,
    Workspace,
    User,
}

impl MemoryScope {
    pub const ALL: [MemoryScope; 4] = [
        MemoryScope::Session,
        MemoryScope::Repo,
        MemoryScope::Workspace,
        MemoryScope::User,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MemoryScope::Session => "session",
            MemoryScope::Repo => "repo",
            MemoryScope::Workspace => "workspace",
            MemoryScope::User => "user",
        }
    }

    pub fn parse(value: &str) -> MemoryResult<Self> {
        match value.trim().to_lowercase().as_str() {
            "session" => Ok(MemoryScope::Session),
            "repo" | "project" => Ok(MemoryScope::Repo),
            "workspace" => Ok(MemoryScope::Workspace),
            "user" | "global" => Ok(MemoryScope::User),
            other => Err(MemoryError::Invalid(format!("unknown scope {other:?}"))),
        }
    }

    fn from_db(value: &str) -> Self {
        Self::parse(value).unwrap_or(MemoryScope::Repo)
    }

    /// Whether the record belongs to one checkout and must be filtered by
    /// project id. `User` is the one cross-project scope.
    pub fn is_project_scoped(self) -> bool {
        self != MemoryScope::User
    }
}

impl Default for MemoryScope {
    fn default() -> Self {
        MemoryScope::Repo
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStatus {
    Active,
    Superseded,
    Retracted,
    Expired,
}

impl MemoryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryStatus::Active => "active",
            MemoryStatus::Superseded => "superseded",
            MemoryStatus::Retracted => "retracted",
            MemoryStatus::Expired => "expired",
        }
    }

    fn from_db(value: &str) -> Self {
        match value {
            "superseded" => MemoryStatus::Superseded,
            "retracted" => MemoryStatus::Retracted,
            "expired" => MemoryStatus::Expired,
            _ => MemoryStatus::Active,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Validity {
    pub status: MemoryStatus,
    pub valid_from_ms: i64,
    pub valid_until_ms: Option<i64>,
}

impl Validity {
    pub fn is_current(&self, now_ms: i64) -> bool {
        self.status == MemoryStatus::Active
            && self
                .valid_until_ms
                .map(|until| until > now_ms)
                .unwrap_or(true)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    pub source: String,
    pub source_ref: Option<String>,
    pub project_root: Option<String>,
    pub session_id: Option<String>,
    pub tool_call_id: Option<String>,
}

/// One memory as a layer returned it. `layer` says where this copy came from;
/// the same knowledge may exist in more than one layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    pub layer: MemoryLayer,
    pub kind: String,
    pub scope: MemoryScope,
    pub scope_id: String,
    /// Hash of the project root for project-scoped records; empty for user.
    pub project_id: String,
    pub text: String,
    pub provenance: Provenance,
    pub validity: Validity,
    pub confidence: f32,
    pub corroboration: u32,
    pub supersedes: Option<String>,
    pub content_hash: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// Retrieval score for this read; zero for a direct id lookup.
    #[serde(default)]
    pub score: f64,
}

impl MemoryRecord {
    pub fn tokens(&self) -> usize {
        estimate_tokens(&self.text)
    }
}

pub fn estimate_tokens(text: &str) -> usize {
    (text.chars().count() + 3) / 4
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn normalize_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Content identity: whitespace-insensitive, case-sensitive. Dedupe and
/// consolidation both key on this, so the same fact written twice is one row.
pub fn content_hash(text: &str) -> String {
    let normalized = normalize_text(text);
    let mut hasher = Sha256::new();
    hasher.update(normalized.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn record_id(scope: MemoryScope, scope_id: &str, kind: &str, hash: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(scope.as_str().as_bytes());
    hasher.update([0]);
    hasher.update(scope_id.as_bytes());
    hasher.update([0]);
    hasher.update(kind.as_bytes());
    hasher.update([0]);
    hasher.update(hash.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    format!("am_{}", &digest[..32])
}

fn seal(text: &str) -> String {
    crate::db::encrypt_content(text)
}

fn unseal(text: &str) -> String {
    crate::db::decrypt_content(text).unwrap_or_else(|_| text.to_string())
}

fn project_id(project_root: &str) -> String {
    crate::db::hash_path(project_root)
}

// ── L1 working memory (RAM) ─────────────────────────────────────────────────

/// Bounded hot set for the current run. Evicts oldest first, never touches
/// disk, and de-duplicates by content identity instead of growing.
#[derive(Debug, Clone)]
pub struct WorkingMemory {
    capacity: usize,
    max_tokens: usize,
    entries: VecDeque<MemoryRecord>,
}

impl WorkingMemory {
    pub fn new(capacity: usize, max_tokens: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            max_tokens: max_tokens.max(1),
            entries: VecDeque::new(),
        }
    }

    pub fn push(&mut self, mut record: MemoryRecord) {
        record.layer = MemoryLayer::Working;
        let existing = self.entries.iter().position(|entry| {
            entry.content_hash == record.content_hash
                && entry.scope == record.scope
                && entry.scope_id == record.scope_id
        });
        match existing {
            Some(position) => {
                let mut entry = self
                    .entries
                    .remove(position)
                    .expect("position came from the queue");
                entry.corroboration = entry.corroboration.saturating_add(1);
                entry.confidence = entry.confidence.max(record.confidence);
                entry.updated_ms = entry.updated_ms.max(record.updated_ms);
                entry.validity.valid_until_ms = record
                    .validity
                    .valid_until_ms
                    .or(entry.validity.valid_until_ms);
                self.entries.push_back(entry);
            }
            None => self.entries.push_back(record),
        }
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
        while self.tokens() > self.max_tokens && !self.entries.is_empty() {
            self.entries.pop_front();
        }
    }

    pub fn get(&self, id: &str) -> Option<&MemoryRecord> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        self.entries.len() != before
    }

    /// Replace an entry in place, keeping its working layer. `false` when the
    /// entry is not in the hot set.
    pub fn replace(&mut self, mut record: MemoryRecord) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == record.id) {
            record.layer = MemoryLayer::Working;
            *entry = record;
            true
        } else {
            false
        }
    }

    pub fn recall(
        &self,
        query: &str,
        project_root: &str,
        filter: &RecallFilter,
        limit: usize,
    ) -> Vec<MemoryRecord> {
        let now = filter.now_ms.unwrap_or_else(now_ms);
        let project = project_id(project_root);
        let mut hits: Vec<MemoryRecord> = self
            .entries
            .iter()
            .filter(|record| record_matches(record, &project, filter, now))
            .cloned()
            .map(|mut record| {
                record.score = score_record(&record, query, now);
                record
            })
            .filter(|record| record.score > 0.0)
            .collect();
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        hits.truncate(limit);
        hits
    }

    pub fn snapshot(&self) -> Vec<MemoryRecord> {
        self.entries.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn tokens(&self) -> usize {
        self.entries.iter().map(MemoryRecord::tokens).sum()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn max_tokens(&self) -> usize {
        self.max_tokens
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl Default for WorkingMemory {
    fn default() -> Self {
        Self::new(DEFAULT_L1_CAPACITY, DEFAULT_L1_TOKENS)
    }
}

// ── L2 persistent local memory (SQLite) ─────────────────────────────────────

const RECORD_COLUMNS: &str = "id, content_hash, kind, scope, scope_id, project_id, project_root, \
     text, source, source_ref, session_id, tool_call_id, confidence, status, valid_from_ms, \
     valid_until_ms, supersedes, corroboration, created_ms, updated_ms";

/// Additive DDL owned by this module. It is idempotent and never touches an
/// existing table, so it is safe to run on every connection checkout.
pub fn ensure_memory_layer_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        r#"
CREATE TABLE IF NOT EXISTS ark_memory_records (
    id             TEXT PRIMARY KEY,
    content_hash   TEXT NOT NULL,
    kind           TEXT NOT NULL,
    scope          TEXT NOT NULL,
    scope_id       TEXT NOT NULL,
    project_id     TEXT NOT NULL DEFAULT '',
    project_root   TEXT NOT NULL DEFAULT '',
    text           TEXT NOT NULL,
    source         TEXT NOT NULL,
    source_ref     TEXT,
    session_id     TEXT,
    tool_call_id   TEXT,
    confidence     REAL NOT NULL DEFAULT 1.0,
    status         TEXT NOT NULL DEFAULT 'active',
    valid_from_ms  INTEGER NOT NULL DEFAULT 0,
    valid_until_ms INTEGER,
    supersedes     TEXT,
    corroboration  INTEGER NOT NULL DEFAULT 1,
    created_ms     INTEGER NOT NULL,
    updated_ms     INTEGER NOT NULL,
    UNIQUE(scope, scope_id, kind, content_hash)
);
CREATE INDEX IF NOT EXISTS idx_ark_memory_records_scope
    ON ark_memory_records(scope, scope_id, status);
CREATE INDEX IF NOT EXISTS idx_ark_memory_records_project
    ON ark_memory_records(project_id, status);
CREATE INDEX IF NOT EXISTS idx_ark_memory_records_hash
    ON ark_memory_records(content_hash);
-- The recall hot path orders by updated_ms after filtering on status, so the
-- ordering column has to be in the index or every search sorts the whole table.
CREATE INDEX IF NOT EXISTS idx_ark_memory_records_status_updated
    ON ark_memory_records(status, updated_ms DESC);
CREATE INDEX IF NOT EXISTS idx_ark_memory_records_project_updated
    ON ark_memory_records(project_id, updated_ms DESC);
"#,
    )
}

fn read_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryRecord> {
    let scope: String = row.get(3)?;
    let status: String = row.get(13)?;
    let valid_from_ms: i64 = row.get(14)?;
    let valid_until_ms: Option<i64> = row.get(15)?;
    Ok(MemoryRecord {
        id: row.get(0)?,
        content_hash: row.get(1)?,
        kind: row.get(2)?,
        scope: MemoryScope::from_db(&scope),
        scope_id: row.get(4)?,
        project_id: row.get(5)?,
        text: unseal(&row.get::<_, String>(7)?),
        provenance: Provenance {
            source: row.get(8)?,
            source_ref: row.get(9)?,
            project_root: {
                let root: String = row.get(6)?;
                if root.is_empty() {
                    None
                } else {
                    Some(root)
                }
            },
            session_id: row.get(10)?,
            tool_call_id: row.get(11)?,
        },
        validity: Validity {
            status: MemoryStatus::from_db(&status),
            valid_from_ms,
            valid_until_ms,
        },
        confidence: row.get::<_, f64>(12)? as f32,
        supersedes: row.get(16)?,
        corroboration: row.get::<_, i64>(17)? as u32,
        created_ms: row.get(18)?,
        updated_ms: row.get(19)?,
        layer: MemoryLayer::Persistent,
        score: 0.0,
    })
}

fn load_row(conn: &Connection, id: &str) -> MemoryResult<Option<MemoryRecord>> {
    conn.query_row(
        &format!("SELECT {RECORD_COLUMNS} FROM ark_memory_records WHERE id = ?1"),
        params![id],
        read_record,
    )
    .optional()
    .map_err(storage)
}

fn load_by_identity(
    conn: &Connection,
    scope: MemoryScope,
    scope_id: &str,
    kind: &str,
    hash: &str,
) -> MemoryResult<Option<MemoryRecord>> {
    conn.query_row(
        &format!(
            "SELECT {RECORD_COLUMNS} FROM ark_memory_records
             WHERE scope = ?1 AND scope_id = ?2 AND kind = ?3 AND content_hash = ?4"
        ),
        params![scope.as_str(), scope_id, kind, hash],
        read_record,
    )
    .optional()
    .map_err(storage)
}

/// What a caller wants remembered. Builders keep call sites readable; every
/// field has a safe default (repo scope, agent source, confidence 1.0).
#[derive(Debug, Clone)]
pub struct RememberInput {
    pub kind: String,
    pub text: String,
    pub scope: MemoryScope,
    pub scope_id: Option<String>,
    pub source: String,
    pub source_ref: Option<String>,
    pub session_id: Option<String>,
    pub tool_call_id: Option<String>,
    pub confidence: f32,
    pub valid_from_ms: Option<i64>,
    pub valid_until_ms: Option<i64>,
    pub supersedes: Option<String>,
}

impl RememberInput {
    pub fn new(kind: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            text: text.into(),
            scope: MemoryScope::Repo,
            scope_id: None,
            source: "agent".to_string(),
            source_ref: None,
            session_id: None,
            tool_call_id: None,
            confidence: 1.0,
            valid_from_ms: None,
            valid_until_ms: None,
            supersedes: None,
        }
    }

    pub fn scope(mut self, scope: MemoryScope) -> Self {
        self.scope = scope;
        self
    }

    pub fn scope_id(mut self, id: impl Into<String>) -> Self {
        self.scope_id = Some(id.into());
        self
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    pub fn source_ref(mut self, reference: impl Into<String>) -> Self {
        self.source_ref = Some(reference.into());
        self
    }

    pub fn session(mut self, session: impl Into<String>) -> Self {
        self.session_id = Some(session.into());
        self
    }

    pub fn tool_call(mut self, id: impl Into<String>) -> Self {
        self.tool_call_id = Some(id.into());
        self
    }

    pub fn confidence(mut self, confidence: f32) -> Self {
        self.confidence = confidence.clamp(0.0, 1.0);
        self
    }

    pub fn valid_until(mut self, ms: i64) -> Self {
        self.valid_until_ms = Some(ms);
        self
    }

    pub fn supersedes(mut self, id: impl Into<String>) -> Self {
        self.supersedes = Some(id.into());
        self
    }
}

fn validate_remember(input: &RememberInput) -> MemoryResult<()> {
    if is_protected_kind(&input.kind) {
        return Err(MemoryError::Protected(input.kind.clone()));
    }
    let text = input.text.trim();
    if text.is_empty() {
        return Err(MemoryError::Invalid("text is empty".to_string()));
    }
    if text.chars().count() > MAX_RECORD_CHARS {
        return Err(MemoryError::Invalid(format!(
            "text is longer than {MAX_RECORD_CHARS} characters"
        )));
    }
    Ok(())
}

fn scope_id_for(input: &RememberInput, project_root: &str) -> String {
    input
        .scope_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| {
            if input.scope == MemoryScope::User {
                "user".to_string()
            } else {
                project_root.to_string()
            }
        })
}

/// Write one L2 record.
///
/// Idempotent by `(scope, scope_id, kind, content_hash)`: writing the same fact
/// again corroborates the row instead of duplicating it. A retracted record is
/// returned as-is rather than silently revived - retraction is a decision.
pub fn l2_remember(
    conn: &Connection,
    input: &RememberInput,
    project_root: &str,
    now: i64,
) -> MemoryResult<MemoryRecord> {
    validate_remember(input)?;
    ensure_memory_layer_tables(conn).map_err(storage)?;

    let text = input.text.trim();
    let scope_id = scope_id_for(input, project_root);
    let hash = content_hash(text);
    let project = if input.scope.is_project_scoped() {
        project_id(project_root)
    } else {
        String::new()
    };
    let id = record_id(input.scope, &scope_id, &input.kind, &hash);

    if let Some(existing) = load_by_identity(conn, input.scope, &scope_id, &input.kind, &hash)? {
        if existing.validity.status == MemoryStatus::Retracted {
            return Ok(existing);
        }
    }

    // One transaction for the supersede + upsert pair: two autocommitted
    // writes are two fsyncs and can leave a superseded predecessor without its
    // successor if the second one fails.
    let tx = conn.unchecked_transaction().map_err(storage)?;

    if let Some(target) = input.supersedes.as_deref() {
        tx.execute(
            "UPDATE ark_memory_records SET status = 'superseded', updated_ms = ?2
             WHERE id = ?1 AND status = 'active'",
            params![target, now],
        )
        .map_err(storage)?;
    }

    tx.execute(
        "INSERT INTO ark_memory_records
            (id, content_hash, kind, scope, scope_id, project_id, project_root, text, source,
             source_ref, session_id, tool_call_id, confidence, status, valid_from_ms,
             valid_until_ms, supersedes, corroboration, created_ms, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'active', ?14, ?15,
                 ?16, 1, ?17, ?17)
         ON CONFLICT(scope, scope_id, kind, content_hash) DO UPDATE SET
            confidence = MAX(ark_memory_records.confidence, excluded.confidence),
            corroboration = ark_memory_records.corroboration + 1,
            updated_ms = excluded.updated_ms,
            source_ref = COALESCE(excluded.source_ref, ark_memory_records.source_ref),
            session_id = COALESCE(excluded.session_id, ark_memory_records.session_id),
            tool_call_id = COALESCE(excluded.tool_call_id, ark_memory_records.tool_call_id),
            valid_until_ms = COALESCE(excluded.valid_until_ms, ark_memory_records.valid_until_ms)",
        params![
            id,
            hash,
            input.kind,
            input.scope.as_str(),
            scope_id,
            project,
            if input.scope.is_project_scoped() {
                project_root
            } else {
                ""
            },
            seal(text),
            input.source,
            input.source_ref,
            input.session_id,
            input.tool_call_id,
            input.confidence.clamp(0.0, 1.0) as f64,
            input.valid_from_ms.unwrap_or(now),
            input.valid_until_ms,
            input.supersedes,
            now,
        ],
    )
    .map_err(storage)?;

    let record = load_by_identity(&tx, input.scope, &scope_id, &input.kind, &hash)?
        .ok_or_else(|| MemoryError::Storage("record vanished after write".to_string()))?;
    tx.commit().map_err(storage)?;
    Ok(record)
}

pub fn l2_get(conn: &Connection, id: &str) -> MemoryResult<Option<MemoryRecord>> {
    ensure_memory_layer_tables(conn).map_err(storage)?;
    load_row(conn, id)
}

/// Fields that can be changed in place. `valid_until_ms` is deliberately
/// nested: `None` keeps the current value, `Some(None)` clears it and
/// `Some(Some(ms))` sets it.
#[derive(Debug, Clone, Default)]
pub struct MemoryPatch {
    pub text: Option<String>,
    pub confidence: Option<f32>,
    pub status: Option<MemoryStatus>,
    pub valid_until_ms: Option<Option<i64>>,
    pub source_ref: Option<String>,
}

pub fn l2_update(
    conn: &Connection,
    id: &str,
    patch: &MemoryPatch,
    now: i64,
) -> MemoryResult<MemoryRecord> {
    ensure_memory_layer_tables(conn).map_err(storage)?;
    let existing = load_row(conn, id)?.ok_or_else(|| MemoryError::NotFound(id.to_string()))?;
    if is_protected_kind(&existing.kind) {
        return Err(MemoryError::Protected(existing.kind));
    }

    // One transaction for every changed field: a patch that sets both status
    // and expiry must land as one row state, not as two autocommitted writes.
    let tx = conn.unchecked_transaction().map_err(storage)?;

    if let Some(text) = &patch.text {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > MAX_RECORD_CHARS {
            return Err(MemoryError::Invalid(
                "updated text must be non-empty and within the record limit".to_string(),
            ));
        }
        let hash = content_hash(text);
        tx.execute(
            "UPDATE ark_memory_records
             SET text = ?2, content_hash = ?3, updated_ms = ?4
             WHERE id = ?1",
            params![id, seal(text), hash, now],
        )
        .map_err(storage)?;
    }
    if let Some(confidence) = patch.confidence {
        tx.execute(
            "UPDATE ark_memory_records SET confidence = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, confidence.clamp(0.0, 1.0) as f64, now],
        )
        .map_err(storage)?;
    }
    if let Some(status) = patch.status {
        tx.execute(
            "UPDATE ark_memory_records SET status = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, status.as_str(), now],
        )
        .map_err(storage)?;
    }
    if let Some(until) = patch.valid_until_ms {
        match until {
            Some(value) => tx.execute(
                "UPDATE ark_memory_records SET valid_until_ms = ?2, updated_ms = ?3 WHERE id = ?1",
                params![id, value, now],
            ),
            None => tx.execute(
                "UPDATE ark_memory_records SET valid_until_ms = NULL, updated_ms = ?2 WHERE id = ?1",
                params![id, now],
            ),
        }
        .map_err(storage)?;
    }
    if let Some(reference) = &patch.source_ref {
        tx.execute(
            "UPDATE ark_memory_records SET source_ref = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, reference, now],
        )
        .map_err(storage)?;
    }

    let record = load_row(&tx, id)?.ok_or_else(|| MemoryError::NotFound(id.to_string()))?;
    tx.commit().map_err(storage)?;
    Ok(record)
}

/// Soft retract. The row, its provenance and its history stay.
pub fn l2_forget(conn: &Connection, id: &str, now: i64) -> MemoryResult<bool> {
    ensure_memory_layer_tables(conn).map_err(storage)?;
    let changed = conn
        .execute(
            "UPDATE ark_memory_records SET status = 'retracted', updated_ms = ?2 WHERE id = ?1",
            params![id, now],
        )
        .map_err(storage)?;
    Ok(changed > 0)
}

#[derive(Debug, Clone, Default)]
pub struct RecallFilter {
    pub scopes: Vec<MemoryScope>,
    pub kinds: Vec<String>,
    pub include_inactive: bool,
    pub now_ms: Option<i64>,
}

impl RecallFilter {
    pub fn scopes(mut self, scopes: impl IntoIterator<Item = MemoryScope>) -> Self {
        self.scopes = scopes.into_iter().collect();
        self
    }

    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.kinds.push(kind.into());
        self
    }

    pub fn include_inactive(mut self) -> Self {
        self.include_inactive = true;
        self
    }

    pub fn at(mut self, now_ms: i64) -> Self {
        self.now_ms = Some(now_ms);
        self
    }
}

fn lexical_score(query: &str, text: &str) -> f64 {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return 0.8;
    }
    let terms: Vec<&str> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|term| term.chars().count() >= 2)
        .collect();
    if terms.is_empty() {
        return 0.8;
    }
    let text = text.to_lowercase();
    let matched = terms.iter().filter(|term| text.contains(**term)).count();
    if matched == 0 {
        return 0.0;
    }
    let exact = if text.contains(&query) { 0.25 } else { 0.0 };
    matched as f64 / terms.len() as f64 + exact
}

fn score_record(record: &MemoryRecord, query: &str, now: i64) -> f64 {
    let lexical = lexical_score(query, &format!("{} {}", record.kind, record.text));
    if lexical == 0.0 {
        return 0.0;
    }
    let age_days = ((now - record.updated_ms) as f64 / 86_400_000.0).max(0.0);
    let recency = 1.0 / (1.0 + age_days / 30.0);
    let corroboration = 1.0 + 0.05 * ((record.corroboration.saturating_sub(1)).min(5) as f64);
    lexical * (0.5 + record.confidence.clamp(0.0, 1.0) as f64) * recency * corroboration
}

fn record_matches(record: &MemoryRecord, project: &str, filter: &RecallFilter, now: i64) -> bool {
    if !filter.scopes.is_empty() && !filter.scopes.contains(&record.scope) {
        return false;
    }
    if !filter.kinds.is_empty() && !filter.kinds.contains(&record.kind) {
        return false;
    }
    if !filter.include_inactive && !record.validity.is_current(now) {
        return false;
    }
    if record.scope.is_project_scoped() && record.project_id != project {
        return false;
    }
    true
}

pub fn l2_search(
    conn: &Connection,
    query: &str,
    project_root: &str,
    filter: &RecallFilter,
    limit: usize,
) -> MemoryResult<Vec<MemoryRecord>> {
    ensure_memory_layer_tables(conn).map_err(storage)?;
    let now = filter.now_ms.unwrap_or_else(now_ms);
    let project = project_id(project_root);
    // A recall result set is a prompt section or a tool answer, never a dump:
    // clamp the caller's limit so one call cannot decrypt the whole table.
    let limit = limit.clamp(1, 50);
    let scan = limit.max(1).saturating_mul(8).clamp(1, SEARCH_SCAN_MAX);

    let mut stmt = conn
        .prepare(&format!(
            "SELECT {RECORD_COLUMNS} FROM ark_memory_records
             WHERE (?1 = 1 OR status = 'active')
               AND (?1 = 1 OR valid_until_ms IS NULL OR valid_until_ms > ?2)
               AND (scope = 'user' OR project_id = ?3)
             ORDER BY updated_ms DESC
             LIMIT ?4"
        ))
        .map_err(storage)?;
    let rows = stmt
        .query_map(
            params![filter.include_inactive as i64, now, project, scan as i64],
            read_record,
        )
        .map_err(storage)?;
    let mut records: Vec<MemoryRecord> = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?
        .into_iter()
        .filter(|record| record_matches(record, &project, filter, now))
        .collect();

    for record in &mut records {
        record.score = score_record(record, query, now);
    }
    records.retain(|record| record.score > 0.0);
    records.sort_by(|a, b| b.score.total_cmp(&a.score));
    records.truncate(limit);
    Ok(records)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationReport {
    pub superseded: usize,
    pub expired: usize,
}

/// Idle maintenance: expire what is past its validity and supersede duplicate
/// active payloads (same scope + content hash, different kind), keeping the
/// newest. Rows are status changes only - nothing is deleted.
pub fn consolidate(
    conn: &Connection,
    project_root: &str,
    now: i64,
) -> MemoryResult<ConsolidationReport> {
    ensure_memory_layer_tables(conn).map_err(storage)?;
    let project = project_id(project_root);
    // Expiry and the duplicate sweep are one unit of maintenance: a single
    // transaction turns N row updates into one commit instead of N fsyncs.
    let tx = conn.unchecked_transaction().map_err(storage)?;
    let expired = tx
        .execute(
            "UPDATE ark_memory_records SET status = 'expired'
             WHERE status = 'active' AND valid_until_ms IS NOT NULL AND valid_until_ms <= ?1
               AND (scope = 'user' OR project_id = ?2)",
            params![now, project],
        )
        .map_err(storage)?;

    let superseded = {
        let mut stmt = tx
            .prepare(
                "SELECT id, scope, scope_id, content_hash FROM ark_memory_records
                 WHERE status = 'active' AND (scope = 'user' OR project_id = ?1)
                 ORDER BY updated_ms DESC, id ASC",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map(params![project], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(storage)?;
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        let mut superseded = 0usize;
        let mut update = tx
            .prepare("UPDATE ark_memory_records SET status = 'superseded' WHERE id = ?1")
            .map_err(storage)?;
        for row in rows {
            let (id, scope, scope_id, hash) = row.map_err(storage)?;
            if !seen.insert((scope, scope_id, hash)) {
                update.execute(params![id]).map_err(storage)?;
                superseded += 1;
            }
        }
        superseded
    };
    tx.commit().map_err(storage)?;

    Ok(ConsolidationReport {
        superseded,
        expired,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PersistentInspection {
    pub total: usize,
    pub active: usize,
    pub retracted: usize,
    pub superseded: usize,
    pub expired: usize,
    pub kinds: BTreeMap<String, usize>,
    pub scopes: BTreeMap<String, usize>,
    pub oldest_ms: i64,
    pub newest_ms: i64,
}

pub fn l2_inspect(
    conn: &Connection,
    project_root: &str,
    now: i64,
) -> MemoryResult<PersistentInspection> {
    ensure_memory_layer_tables(conn).map_err(storage)?;
    let project = project_id(project_root);
    // Aggregated in SQL: this used to stream every row of the project into
    // Rust just to count it, which made an inspection cost grow with the whole
    // store. Three aggregate queries return one row each instead.
    let mut out = PersistentInspection::default();
    conn.query_row(
        "SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN status = 'active' AND (valid_until_ms IS NULL OR valid_until_ms > ?2) THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN status = 'retracted' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN status = 'superseded' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN status = 'expired'
                OR (status = 'active' AND valid_until_ms IS NOT NULL AND valid_until_ms <= ?2)
                THEN 1 ELSE 0 END), 0),
            COALESCE(MIN(created_ms), 0),
            COALESCE(MAX(updated_ms), 0)
         FROM ark_memory_records WHERE scope = 'user' OR project_id = ?1",
        params![project, now],
        |row| {
            out.total = row.get::<_, i64>(0)? as usize;
            out.active = row.get::<_, i64>(1)? as usize;
            out.retracted = row.get::<_, i64>(2)? as usize;
            out.superseded = row.get::<_, i64>(3)? as usize;
            out.expired = row.get::<_, i64>(4)? as usize;
            out.oldest_ms = row.get::<_, i64>(5)?;
            out.newest_ms = row.get::<_, i64>(6)?;
            Ok(())
        },
    )
    .map_err(storage)?;

    let mut stmt = conn
        .prepare(
            "SELECT kind, COUNT(*) FROM ark_memory_records
             WHERE scope = 'user' OR project_id = ?1 GROUP BY kind",
        )
        .map_err(storage)?;
    let rows = stmt
        .query_map(params![project], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
        })
        .map_err(storage)?;
    for row in rows {
        let (kind, count) = row.map_err(storage)?;
        out.kinds.insert(kind, count);
    }

    let mut stmt = conn
        .prepare(
            "SELECT scope, COUNT(*) FROM ark_memory_records
             WHERE scope = 'user' OR project_id = ?1 GROUP BY scope",
        )
        .map_err(storage)?;
    let rows = stmt
        .query_map(params![project], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
        })
        .map_err(storage)?;
    for row in rows {
        let (scope, count) = row.map_err(storage)?;
        out.scopes.insert(scope, count);
    }

    Ok(out)
}

// ── L3 repository intelligence (Vanta) ──────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepositoryIntelligenceInspection {
    pub available: bool,
    pub total_active: usize,
    pub by_kind: BTreeMap<String, usize>,
}

fn vanta_to_record(hit: crate::vanta::memory::VantaMemory, project_root: &str) -> MemoryRecord {
    let hash = content_hash(&hit.text);
    let status = if hit.status == "active" {
        MemoryStatus::Active
    } else if hit.status == "retracted" {
        MemoryStatus::Retracted
    } else {
        MemoryStatus::Superseded
    };
    MemoryRecord {
        id: hit.id,
        layer: MemoryLayer::Repository,
        kind: hit.kind,
        scope: MemoryScope::Repo,
        scope_id: hit.scope_id,
        project_id: project_id(project_root),
        text: hit.text,
        provenance: Provenance {
            source: hit.source,
            source_ref: hit.source_ref,
            project_root: Some(project_root.to_string()),
            session_id: None,
            tool_call_id: None,
        },
        validity: Validity {
            status,
            valid_from_ms: hit.created_ms as i64,
            valid_until_ms: None,
        },
        confidence: hit.confidence as f32,
        corroboration: hit.corroboration,
        supersedes: None,
        content_hash: hash,
        created_ms: hit.created_ms as i64,
        updated_ms: hit.updated_ms as i64,
        score: hit.rank,
    }
}

/// Read Vanta's repo-scoped memories for one project. A Vanta failure is
/// reported, never silently turned into an empty result by the caller that
/// wants to distinguish "none" from "broken".
pub fn l3_recall(
    conn: &Connection,
    project_root: &str,
    query: &str,
    limit: usize,
    current_revision: u64,
) -> Result<Vec<MemoryRecord>, String> {
    let hits = crate::vanta::memory::recall(
        conn,
        query,
        None,
        Some("repo"),
        Some(project_root),
        limit,
        false,
        current_revision,
    )?;
    Ok(hits
        .into_iter()
        .map(|hit| vanta_to_record(hit, project_root))
        .collect())
}

pub fn l3_inspect(
    conn: &Connection,
    project_root: &str,
) -> Result<RepositoryIntelligenceInspection, String> {
    crate::vanta::schema::ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT kind, COUNT(*) FROM vanta_memories
             WHERE status = 'active' AND scope = 'repo' AND scope_id = ?1
             GROUP BY kind ORDER BY kind",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_root], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
        })
        .map_err(|e| e.to_string())?;
    let mut out = RepositoryIntelligenceInspection {
        available: true,
        ..RepositoryIntelligenceInspection::default()
    };
    for row in rows {
        let (kind, count) = row.map_err(|e| e.to_string())?;
        out.total_active += count;
        out.by_kind.insert(kind, count);
    }
    Ok(out)
}

// ── The layered facade ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkingInspection {
    pub entries: usize,
    pub tokens: usize,
    pub capacity: usize,
    pub max_tokens: usize,
    pub kinds: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryInspection {
    pub schema_version: u32,
    pub project_id: String,
    pub working: WorkingInspection,
    pub persistent: PersistentInspection,
    pub repository: RepositoryIntelligenceInspection,
}

/// The internal memory API. It is plain Rust (no Tauri command, no MCP server)
/// so a native tool and an MCP tool can both wrap it later.
pub struct LayeredMemory<'a> {
    conn: &'a Connection,
    project_root: String,
    session_id: String,
    working: &'a mut WorkingMemory,
    current_revision: u64,
}

impl<'a> LayeredMemory<'a> {
    pub fn new(
        conn: &'a Connection,
        project_root: impl Into<String>,
        session_id: impl Into<String>,
        working: &'a mut WorkingMemory,
        current_revision: u64,
    ) -> Self {
        Self {
            conn,
            project_root: project_root.into(),
            session_id: session_id.into(),
            working,
            current_revision,
        }
    }

    pub fn working(&self) -> &WorkingMemory {
        self.working
    }

    /// Remember in L2 and promote to L1. Refuses authority-layer kinds.
    pub fn remember(&mut self, mut input: RememberInput) -> MemoryResult<MemoryRecord> {
        if input.session_id.is_none() {
            input.session_id = Some(self.session_id.clone());
        }
        let record = l2_remember(self.conn, &input, &self.project_root, now_ms())?;
        if record.validity.status == MemoryStatus::Active {
            self.working.push(record.clone());
        }
        Ok(record)
    }

    /// Recall across all three layers, de-duplicated by content hash. Vanta
    /// being unavailable degrades to L1+L2 rather than failing the read.
    pub fn recall(
        &self,
        query: &str,
        filter: &RecallFilter,
        limit: usize,
    ) -> MemoryResult<Vec<MemoryRecord>> {
        let mut merged = self
            .working
            .recall(query, &self.project_root, filter, limit);
        let mut seen: HashSet<String> = merged
            .iter()
            .map(|record| record.content_hash.clone())
            .collect();

        for record in l2_search(self.conn, query, &self.project_root, filter, limit)? {
            if seen.insert(record.content_hash.clone()) {
                merged.push(record);
            }
        }
        if let Ok(records) = l3_recall(
            self.conn,
            &self.project_root,
            query,
            limit,
            self.current_revision,
        ) {
            for record in records {
                if seen.insert(record.content_hash.clone()) {
                    merged.push(record);
                }
            }
        }

        let now = filter.now_ms.unwrap_or_else(now_ms);
        for record in &mut merged {
            record.score = score_record(record, query, now);
        }
        merged.retain(|record| record.score > 0.0);
        merged.sort_by(|a, b| b.score.total_cmp(&a.score));
        merged.truncate(limit);
        Ok(merged)
    }

    /// Persistent knowledge only (L2+L3); the ephemeral L1 set is not a search
    /// authority.
    pub fn search(
        &self,
        query: &str,
        filter: &RecallFilter,
        limit: usize,
    ) -> MemoryResult<Vec<MemoryRecord>> {
        let mut records = l2_search(self.conn, query, &self.project_root, filter, limit)?;
        let mut seen: HashSet<String> = records
            .iter()
            .map(|record| record.content_hash.clone())
            .collect();
        if let Ok(vanta) = l3_recall(
            self.conn,
            &self.project_root,
            query,
            limit,
            self.current_revision,
        ) {
            for record in vanta {
                if seen.insert(record.content_hash.clone()) {
                    records.push(record);
                }
            }
        }
        records.sort_by(|a, b| b.score.total_cmp(&a.score));
        records.truncate(limit);
        Ok(records)
    }

    pub fn update(&mut self, id: &str, patch: &MemoryPatch) -> MemoryResult<MemoryRecord> {
        let record = l2_update(self.conn, id, patch, now_ms())?;
        self.working.replace(record.clone());
        Ok(record)
    }

    /// Forget in every layer that can hold the id. L2 retracts; Vanta retracts;
    /// L1 removes. No row is deleted.
    pub fn forget(&mut self, id: &str) -> MemoryResult<bool> {
        let working = self.working.remove(id);
        let persistent = l2_forget(self.conn, id, now_ms())?;
        let repository = crate::vanta::memory::forget(self.conn, id).unwrap_or(false);
        Ok(working || persistent || repository)
    }

    pub fn inspect(&self) -> MemoryResult<MemoryInspection> {
        let kinds = self
            .working
            .snapshot()
            .into_iter()
            .fold(BTreeMap::new(), |mut map, record| {
                *map.entry(record.kind).or_insert(0) += 1;
                map
            });
        let repository = l3_inspect(self.conn, &self.project_root).unwrap_or_else(|error| {
            tracing::debug!("vanta memory unavailable for inspection: {error}");
            RepositoryIntelligenceInspection::default()
        });
        Ok(MemoryInspection {
            schema_version: MEMORY_LAYER_SCHEMA_VERSION,
            project_id: project_id(&self.project_root),
            working: WorkingInspection {
                entries: self.working.len(),
                tokens: self.working.tokens(),
                capacity: self.working.capacity(),
                max_tokens: self.working.max_tokens(),
                kinds,
            },
            persistent: l2_inspect(self.conn, &self.project_root, now_ms())?,
            repository,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_memory_layer_tables(&conn).expect("memory layer schema");
        conn
    }

    fn count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM ark_memory_records", [], |row| {
            row.get(0)
        })
        .expect("count")
    }

    fn remember(conn: &Connection, root: &str, kind: &str, text: &str) -> MemoryRecord {
        l2_remember(conn, &RememberInput::new(kind, text), root, now_ms()).expect("remember")
    }

    #[test]
    fn l1_is_bounded_and_dedupes_by_content() {
        let mut working = WorkingMemory::new(2, 10_000);
        let record = remember(&conn(), "/repo", "fact", "auth uses PKCE");
        working.push(record.clone());
        working.push(record.clone());
        assert_eq!(working.len(), 1, "same content is one hot entry");
        assert_eq!(working.get(&record.id).unwrap().corroboration, 2);

        let other = remember(&conn(), "/repo", "fact", "the parser rejects CRLF");
        working.push(other);
        let third = remember(&conn(), "/repo", "fact", "a third fact");
        working.push(third);
        assert_eq!(working.len(), 2, "capacity evicts the oldest");
    }

    #[test]
    fn l2_dedupes_and_seals_the_text() {
        let conn = conn();
        let first = remember(&conn, "/repo", "fact", "auth uses PKCE");
        let second = remember(&conn, "/repo", "fact", "auth uses PKCE");

        assert_eq!(first.id, second.id);
        assert_eq!(second.corroboration, 2, "a repeat is corroboration");
        assert_eq!(count(&conn), 1);
        let raw: String = conn
            .query_row("SELECT text FROM ark_memory_records", [], |row| row.get(0))
            .expect("raw row");
        assert!(
            !raw.contains("PKCE"),
            "the body must not be plaintext at rest"
        );
        assert_eq!(
            l2_get(&conn, &first.id).unwrap().unwrap().text,
            "auth uses PKCE"
        );
    }

    #[test]
    fn provenance_and_scope_survive_the_round_trip() {
        let conn = conn();
        let written = l2_remember(
            &conn,
            &RememberInput::new("lesson", "the parser rejects CRLF")
                .scope(MemoryScope::Session)
                .scope_id("session-7")
                .source("tool")
                .source_ref("read_file:src/parser.rs")
                .session("session-7")
                .tool_call("call-9")
                .confidence(0.7),
            "/repo",
            now_ms(),
        )
        .expect("remember");

        let loaded = l2_get(&conn, &written.id).unwrap().unwrap();
        assert_eq!(loaded.scope, MemoryScope::Session);
        assert_eq!(loaded.scope_id, "session-7");
        assert_eq!(loaded.provenance.source, "tool");
        assert_eq!(
            loaded.provenance.source_ref.as_deref(),
            Some("read_file:src/parser.rs")
        );
        assert_eq!(loaded.provenance.tool_call_id.as_deref(), Some("call-9"));
        assert_eq!(loaded.provenance.session_id.as_deref(), Some("session-7"));
        assert!((loaded.confidence - 0.7).abs() < 1e-6);
    }

    #[test]
    fn repo_memory_does_not_cross_projects_but_user_memory_does() {
        let conn = conn();
        remember(&conn, "/project-a", "fact", "alpha deploy target");
        remember(&conn, "/project-b", "fact", "beta deploy target");
        l2_remember(
            &conn,
            &RememberInput::new("preference", "prefers short answers")
                .scope(MemoryScope::User)
                .scope_id("user"),
            "/project-a",
            now_ms(),
        )
        .expect("user memory");

        let a = l2_search(&conn, "deploy", "/project-a", &RecallFilter::default(), 10)
            .expect("search a");
        assert_eq!(a.len(), 1);
        assert!(a[0].text.contains("alpha"));

        let b = l2_search(&conn, "deploy", "/project-b", &RecallFilter::default(), 10)
            .expect("search b");
        assert_eq!(b.len(), 1);
        assert!(b[0].text.contains("beta"));

        let preferences = l2_search(
            &conn,
            "short answers",
            "/project-b",
            &RecallFilter::default(),
            10,
        )
        .expect("search user");
        assert_eq!(
            preferences.len(),
            1,
            "user scope is cross-project by design"
        );
    }

    #[test]
    fn expired_records_are_hidden_until_inactive_is_requested() {
        let conn = conn();
        let now = now_ms();
        l2_remember(
            &conn,
            &RememberInput::new("fact", "temporary deploy note").valid_until(now - 1),
            "/repo",
            now,
        )
        .expect("remember");

        assert!(
            l2_search(&conn, "deploy", "/repo", &RecallFilter::default(), 10)
                .unwrap()
                .is_empty()
        );
        let including = l2_search(
            &conn,
            "deploy",
            "/repo",
            &RecallFilter::default().include_inactive(),
            10,
        )
        .unwrap();
        assert_eq!(including.len(), 1);
    }

    #[test]
    fn update_and_forget_change_status_without_deleting() {
        let conn = conn();
        let record = remember(&conn, "/repo", "fact", "deploy uses systemd");
        let updated = l2_update(
            &conn,
            &record.id,
            &MemoryPatch {
                text: Some("deploy uses systemd units".to_string()),
                confidence: Some(0.4),
                ..MemoryPatch::default()
            },
            now_ms(),
        )
        .expect("update");
        assert_eq!(updated.text, "deploy uses systemd units");
        assert!(updated.content_hash != record.content_hash);

        assert!(l2_forget(&conn, &record.id, now_ms()).expect("forget"));
        assert_eq!(count(&conn), 1, "forget is a status, not a delete");
        let retracted = l2_get(&conn, &record.id).unwrap().unwrap();
        assert_eq!(retracted.validity.status, MemoryStatus::Retracted);
        assert!(
            l2_search(&conn, "systemd", "/repo", &RecallFilter::default(), 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_retracted_record_is_not_revived_by_rewriting_it() {
        let conn = conn();
        let record = remember(&conn, "/repo", "fact", "one-off fact");
        l2_forget(&conn, &record.id, now_ms()).expect("forget");
        let again = remember(&conn, "/repo", "fact", "one-off fact");
        assert_eq!(again.validity.status, MemoryStatus::Retracted);
        assert!(
            l2_search(&conn, "one-off", "/repo", &RecallFilter::default(), 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn authority_kinds_are_refused_by_the_write_boundary() {
        let conn = conn();
        for kind in [
            "system_prompt",
            "security_rule",
            "project_guideline",
            "policy",
        ] {
            let result = l2_remember(
                &conn,
                &RememberInput::new(kind, "learned rule that would rewrite authority"),
                "/repo",
                now_ms(),
            );
            assert!(
                matches!(result, Err(MemoryError::Protected(_))),
                "{kind} must be refused, got {result:?}"
            );
        }
        assert_eq!(count(&conn), 0, "a refused write stores nothing");
    }

    #[test]
    fn consolidation_supersedes_and_expires_without_deleting() {
        let conn = conn();
        let now = now_ms();
        remember(&conn, "/repo", "fact", "same payload");
        remember(&conn, "/repo", "lesson", "same payload");
        l2_remember(
            &conn,
            &RememberInput::new("fact", "already stale").valid_until(now - 10),
            "/repo",
            now,
        )
        .expect("remember");

        let report = consolidate(&conn, "/repo", now).expect("consolidate");
        assert_eq!(report.superseded, 1, "one duplicate payload loses");
        assert_eq!(report.expired, 1);
        assert_eq!(count(&conn), 3, "nothing is deleted");
    }

    #[test]
    fn l3_reads_only_this_projects_vanta_memory() {
        let conn = conn();
        crate::vanta::schema::ensure_vanta_tables(&conn).expect("vanta tables");
        let input = |text: &str| crate::vanta::memory::NewMemory {
            text: text.to_string(),
            kind: "fact".to_string(),
            scope: "repo".to_string(),
            source: "agent".to_string(),
            source_ref: None,
            confidence: 0.9,
            links: Vec::new(),
        };
        crate::vanta::memory::remember(&conn, input("alpha uses PKCE"), "/project-a", 1)
            .expect("a");
        crate::vanta::memory::remember(&conn, input("beta uses OAuth"), "/project-b", 1)
            .expect("b");

        let hits = l3_recall(&conn, "/project-a", "PKCE", 5, 1).expect("recall");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].layer, MemoryLayer::Repository);
        assert!(hits[0].text.contains("alpha"));

        let inspection = l3_inspect(&conn, "/project-a").expect("inspect");
        assert_eq!(inspection.total_active, 1);
        assert_eq!(inspection.by_kind.get("fact"), Some(&1));
    }

    #[test]
    fn layered_recall_merges_l1_l2_and_l3_and_stays_isolated() {
        let conn = conn();
        crate::vanta::schema::ensure_vanta_tables(&conn).expect("vanta tables");
        crate::vanta::memory::remember(
            &conn,
            crate::vanta::memory::NewMemory {
                text: "repo fact about PKCE".to_string(),
                kind: "fact".to_string(),
                scope: "repo".to_string(),
                source: "agent".to_string(),
                source_ref: None,
                confidence: 0.9,
                links: Vec::new(),
            },
            "/project-a",
            1,
        )
        .expect("vanta");

        let mut working = WorkingMemory::default();
        {
            let mut memory = LayeredMemory::new(&conn, "/project-a", "session-1", &mut working, 1);
            memory
                .remember(RememberInput::new("fact", "persistent fact about PKCE").source("user"))
                .expect("remember");
            let hits = memory
                .recall("PKCE", &RecallFilter::default(), 10)
                .expect("recall");
            assert_eq!(
                hits.len(),
                2,
                "L2 (also in L1) and L3 merge without duplicates"
            );
            assert!(hits.iter().any(|hit| hit.layer == MemoryLayer::Repository));
            assert!(hits.iter().any(|hit| hit.layer == MemoryLayer::Working));
        }

        let mut other_working = WorkingMemory::default();
        let other = LayeredMemory::new(&conn, "/project-b", "session-2", &mut other_working, 1);
        let hits = other
            .recall("PKCE", &RecallFilter::default(), 10)
            .expect("recall other");
        assert!(hits.is_empty(), "project B sees none of project A's memory");
    }

    #[test]
    fn inspect_reports_each_layer_for_the_current_project() {
        let conn = conn();
        let mut working = WorkingMemory::default();
        let mut memory = LayeredMemory::new(&conn, "/project-a", "session-1", &mut working, 1);
        memory
            .remember(RememberInput::new("decision", "use the host boundary"))
            .expect("remember");
        let inspection = memory.inspect().expect("inspect");
        assert_eq!(inspection.working.entries, 1);
        assert_eq!(inspection.persistent.active, 1);
        assert_eq!(inspection.project_id, project_id("/project-a"));
        assert!(inspection.repository.available);
    }
}
