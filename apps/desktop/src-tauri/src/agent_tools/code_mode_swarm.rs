//! Durable batch swarm scheduler behind Code Mode's `haru.swarm` API.
//!
//! A **batch** is a keyed, ordered set of supervised worker tasks. Every item is
//! dispatched through the ordinary supervised `delegate_task` path
//! ([`crate::supervision::delegate_from_tool`]) by invoking the Code Mode host
//! callback with canonical `delegate_task` arguments, so each item passes the
//! same host permission gate (`authorize_code_mode_inner`), runs in the same
//! active session, and lands on the same supervision board as a direct call.
//! This module never touches `supervision.rs`; it reads the board through the
//! public `supervision_board` command and cancels workers through
//! `swarm::runner::cancel_sub_agent`.
//!
//! ## Properties
//!
//! - **Durable + idempotent.** Batches and items live in the user-global SQLite
//!   database (`aleph_swarm_batches`, `aleph_swarm_items`). A batch id and item
//!   ids are deterministic hashes of `(project_dir, key)` and the item
//!   definitions, so re-submitting the identical batch under the same key
//!   returns the existing batch instead of creating new work. A conflicting
//!   definition under the same key is refused.
//! - **Exact reconciliation.** `status`/`results` read the supervision board and
//!   settle every running item from its own dispatch row: `completed` → `done`
//!   with the worker summary and changed files, `failed` → `failed` with the
//!   worker error. A task that is not visible in the board window stays
//!   `running` rather than fabricating an outcome.
//! - **Bounded concurrency.** At most `concurrency` (default 4, max 16) items of
//!   a batch are running at once; `reconcile_and_pump` dispatches queued items
//!   only as settled workers free slots.
//! - **In-call drain.** `op: "drain"` keeps reconciling and dispatching while it
//!   waits for worker events (bounded fallback), never past the script
//!   deadline, and returns resumable state when its timeout expires.
//! - **Retry / cancel / status.** Failed items can be retried explicitly (whole
//!   batch or one item) or automatically via `max_retries`; cancel marks queued
//!   items cancelled and signals running workers through `cancel_sub_agent`.
//! - **Large batches.** Up to [`MAX_BATCH_ITEMS`] (100) items per batch; nothing
//!   caps a batch at 20.
//! - **Explicit micro/pure only.** An item's `kind` may be a base delegate kind
//!   or an explicitly marked micro/pure kind (`micro`, `pure`, `research:micro`,
//!   `read:pure`, …). The worker's profile and schema restrictions are resolved
//!   by the supervised runner from that exact kind; an unmarked kind never gets
//!   the micro profile.
//!
//! The scheduler core ([`execute_op`]) is generic over [`SwarmStore`],
//! [`SwarmHost`] and a dispatch closure, so the 5/25/50/100 item tests drive the
//! real pump/reconcile code with an in-memory store and a deterministic fake
//! host — no LLM, no Node, no timers.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Canonical Code Mode catalog tool name for the batch swarm API.
pub const SWARM_TOOL: &str = "swarm_batch";

/// Largest batch accepted in one submission. Batches above 20 items are normal
/// (`25`, `50` and `100` are covered by the deterministic tests).
pub const MAX_BATCH_ITEMS: usize = 100;

/// Upper bound for simultaneous workers inside one batch.
pub const MAX_CONCURRENCY: u32 = 16;

/// Concurrency used when the caller omits it (or passes 0).
pub const DEFAULT_CONCURRENCY: u32 = 4;

/// Upper bound for automatic retries of a failed worker.
pub const MAX_RETRIES: u32 = 5;

/// Default bounded wait for `op: "drain"` when the caller sends no timeout.
pub const DEFAULT_DRAIN_MS: u64 = 30_000;

/// Longest bounded wait `drain` accepts from the caller.
pub const MAX_DRAIN_MS: u64 = 300_000;

/// Shortest wait `drain` accepts from the caller (a shorter request is clamped).
const MIN_DRAIN_MS: u64 = 100;

/// Time kept free at the end of the script deadline so a drained batch can
/// still return its resumable snapshot instead of being killed by the timeout.
const SCRIPT_DEADLINE_MARGIN: Duration = Duration::from_secs(2);

/// Bounded fallback wait between reconciliations when no worker event arrives.
#[cfg(test)]
const DRAIN_FALLBACK: Duration = Duration::from_millis(5);
/// Bounded fallback wait between reconciliations when no worker event arrives.
#[cfg(not(test))]
const DRAIN_FALLBACK: Duration = Duration::from_millis(250);

/// Base worker kinds the supervised `delegate_task` schema accepts.
///
/// Explicitly marked micro/pure kinds are accepted in addition; see
/// [`is_allowed_kind`].
pub const ALLOWED_KINDS: &[&str] = &["research", "edit", "verify", "pr", "bug"];

/// True when `kind` is a base supervised worker kind or an explicitly marked
/// micro/pure kind.
///
/// Micro/pure is opt-in only: `micro`/`pure` run prompt-only workers (no tools,
/// memory or repo context) and marked read-only kinds (`research:micro`,
/// `read:pure`, `micro-read`, …) run under the restricted micro profile with
/// the pure read-only tool allowlist
/// ([`crate::swarm::micro::MicroProfile`]). An ordinary, unmarked kind never
/// gets the micro profile.
pub fn is_allowed_kind(kind: &str) -> bool {
    let normalized = kind.trim().to_ascii_lowercase();
    ALLOWED_KINDS.contains(&normalized.as_str())
        || crate::swarm::micro::MicroProfile::for_kind(&normalized).is_some()
}

const TOP_LEVEL_ARGS: &[&str] = &[
    "op",
    "key",
    "items",
    "concurrency",
    "max_retries",
    "item",
    "limit",
    "timeout_ms",
];

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ── Data model ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl ItemState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "done" => Some(Self::Done),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// One item as submitted by a caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmItemSpec {
    /// Stable item id within the batch (`#1`, `#2`, … by default).
    pub id: String,
    pub title: String,
    pub task: String,
    pub context: String,
    pub kind: String,
    /// Optional provider pin for this worker's model.
    #[serde(default)]
    pub provider: Option<String>,
    /// Optional model pin for this worker's model.
    #[serde(default)]
    pub model: Option<String>,
}

/// Durable per-item state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmItem {
    pub index: usize,
    pub id: String,
    pub title: String,
    pub task: String,
    pub context: String,
    pub kind: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub state: ItemState,
    pub attempts: u32,
    pub task_id: Option<String>,
    pub dispatch_id: Option<String>,
    pub sub_agent_id: Option<String>,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub changed_files: Vec<String>,
    pub updated_at_ms: i64,
}

/// Durable batch record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmBatch {
    pub id: String,
    pub key: String,
    pub project_dir: String,
    /// Conversation thread that owns this batch. Lookups are scoped by it, so
    /// another thread in the same project cannot read or drive the batch.
    pub thread_id: String,
    pub spec_hash: String,
    pub concurrency: u32,
    pub max_retries: u32,
    pub cancelled: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub items: Vec<SwarmItem>,
}

/// Identifiers returned by one supervised `delegate_task` dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchOutcome {
    pub task_id: String,
    pub dispatch_id: String,
    pub sub_agent_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwarmOp {
    Submit,
    Status,
    Results,
    Retry,
    Cancel,
    List,
    Drain,
}

impl SwarmOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submit => "submit",
            Self::Status => "status",
            Self::Results => "results",
            Self::Retry => "retry",
            Self::Cancel => "cancel",
            Self::List => "list",
            Self::Drain => "drain",
        }
    }
}

/// Parsed and validated request for one `swarm_batch` call.
#[derive(Debug, Clone)]
pub struct SwarmRequest {
    pub op: SwarmOp,
    pub key: Option<String>,
    pub items: Vec<SwarmItemSpec>,
    pub concurrency: Option<u32>,
    pub max_retries: Option<u32>,
    pub item: Option<String>,
    pub limit: Option<u32>,
    pub timeout_ms: Option<u32>,
}

/// Where one `swarm_batch` call runs: the Code Mode working directory, the
/// caller's thread and the script deadline.
///
/// Batches are keyed by `(project_dir, thread_id, key)`: a key from another
/// thread is rejected even inside the same project. `deadline` bounds `drain`
/// so it can return a resumable snapshot before the script timeout fires.
#[derive(Debug, Clone, Copy)]
pub struct SwarmScope<'a> {
    pub project_dir: &'a str,
    pub thread_id: &'a str,
    pub deadline: Option<Instant>,
}

// ── Parsing / validation ────────────────────────────────────────────────────

fn optional_non_empty_string(
    args: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => {
            if value.len() > 200 {
                return Err(format!(
                    "swarm_batch argument '{key}' is too long (max 200 chars)"
                ));
            }
            Ok(Some(value.trim().to_string()))
        }
        Some(Value::String(_)) => Err(format!(
            "swarm_batch argument '{key}' must be a non-empty string"
        )),
        Some(_) => Err(format!("swarm_batch argument '{key}' must be a string")),
    }
}

fn optional_u32(args: &serde_json::Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(number) if number <= u64::from(u32::MAX) => Ok(Some(number as u32)),
            _ => Err(format!(
                "swarm_batch argument '{key}' must be a non-negative integer"
            )),
        },
    }
}

fn optional_item_string(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    index: usize,
) -> Result<String, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(format!(
            "swarm_batch items[{index}] field '{key}' must be a string"
        )),
    }
}

/// Optional per-item provider/model pin. Blank strings mean "not set"; the
/// value is bounded and the provider is normalized like every other provider id.
fn optional_item_choice(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    index: usize,
) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.trim().is_empty() => Ok(None),
        Some(Value::String(value)) if value.len() <= 200 => {
            let value = value.trim().to_string();
            Ok(Some(if key == "provider" {
                value.to_ascii_lowercase()
            } else {
                value
            }))
        }
        Some(Value::String(_)) => Err(format!(
            "swarm_batch items[{index}] field '{key}' is too long (max 200 chars)"
        )),
        Some(_) => Err(format!(
            "swarm_batch items[{index}] field '{key}' must be a string"
        )),
    }
}

fn parse_item(entry: &Value, index: usize) -> Result<SwarmItemSpec, String> {
    let obj = entry
        .as_object()
        .ok_or_else(|| format!("swarm_batch items[{index}] must be an object"))?;
    for key in obj.keys() {
        if ![
            "id", "title", "task", "context", "kind", "provider", "model",
        ]
        .contains(&key.as_str())
        {
            return Err(format!(
                "swarm_batch items[{index}] does not accept field '{key}'"
            ));
        }
    }
    let task = match obj.get("task") {
        Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
        _ => {
            return Err(format!(
                "swarm_batch items[{index}] requires a non-empty 'task' string"
            ))
        }
    };
    let id = match obj.get("id") {
        None | Some(Value::Null) => format!("#{}", index + 1),
        Some(Value::String(id)) if !id.trim().is_empty() && id.len() <= 120 => {
            id.trim().to_string()
        }
        Some(_) => {
            return Err(format!(
                "swarm_batch items[{index}] field 'id' must be a non-empty string up to 120 chars"
            ))
        }
    };
    let title = optional_item_string(obj, "title", index)?;
    let context = optional_item_string(obj, "context", index)?;
    let kind = match obj.get("kind") {
        None | Some(Value::Null) => "edit".to_string(),
        Some(Value::String(kind)) => {
            let normalized = kind.trim().to_ascii_lowercase();
            if !is_allowed_kind(&normalized) {
                return Err(format!(
                    "swarm_batch items[{index}] kind '{kind}' is not one of {} or an explicitly \
                     marked micro/pure kind (micro, pure, research:micro, read:pure, …)",
                    ALLOWED_KINDS.join(", ")
                ));
            }
            normalized
        }
        Some(_) => {
            return Err(format!(
                "swarm_batch items[{index}] field 'kind' must be a string"
            ))
        }
    };
    Ok(SwarmItemSpec {
        id,
        title,
        task,
        context,
        kind,
        provider: optional_item_choice(obj, "provider", index)?,
        model: optional_item_choice(obj, "model", index)?,
    })
}

/// Validate `swarm_batch` arguments into a [`SwarmRequest`].
///
/// Shared by the Code Mode protocol resolver (so a bad call is reported as an
/// `invalid_call` before the scheduler runs), by the scheduler entry point and
/// re-exported as `code_mode::parse_swarm_request` for external callers.
pub fn parse_request(args: &Value) -> Result<SwarmRequest, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| "swarm_batch arguments must be a JSON object".to_string())?;
    for key in obj.keys() {
        if !TOP_LEVEL_ARGS.contains(&key.as_str()) {
            return Err(format!("swarm_batch does not accept argument '{key}'"));
        }
    }
    let op_raw = match obj.get("op") {
        None | Some(Value::Null) => {
            if obj.get("items").is_some_and(|value| !value.is_null()) {
                "submit".to_string()
            } else {
                return Err(
                    "swarm_batch requires 'op' (submit, status, results, retry, cancel, list)"
                        .to_string(),
                );
            }
        }
        Some(Value::String(op)) => op.trim().to_ascii_lowercase(),
        Some(_) => return Err("swarm_batch argument 'op' must be a string".to_string()),
    };
    let op = match op_raw.as_str() {
        "submit" | "start" | "run" => SwarmOp::Submit,
        "status" | "get" => SwarmOp::Status,
        "results" | "result" => SwarmOp::Results,
        "retry" => SwarmOp::Retry,
        "cancel" => SwarmOp::Cancel,
        "list" => SwarmOp::List,
        "drain" | "wait" => SwarmOp::Drain,
        other => {
            return Err(format!(
                "swarm_batch: unknown op '{other}'; use submit, status, results, retry, cancel, list, or drain"
            ))
        }
    };
    let key = optional_non_empty_string(obj, "key")?;
    let item = optional_non_empty_string(obj, "item")?;
    let concurrency = optional_u32(obj, "concurrency")?;
    let max_retries = optional_u32(obj, "max_retries")?;
    let limit = optional_u32(obj, "limit")?;
    let timeout_ms = optional_u32(obj, "timeout_ms")?;
    let items = match obj.get("items") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(entries)) => {
            if entries.len() > MAX_BATCH_ITEMS {
                return Err(format!(
                    "swarm_batch accepts at most {MAX_BATCH_ITEMS} items per batch; got {}",
                    entries.len()
                ));
            }
            let mut specs = Vec::with_capacity(entries.len());
            let mut seen: HashSet<String> = HashSet::new();
            for (index, entry) in entries.iter().enumerate() {
                let spec = parse_item(entry, index)?;
                if !seen.insert(spec.id.clone()) {
                    return Err(format!(
                        "swarm_batch item id '{}' is duplicated; item ids must be unique",
                        spec.id
                    ));
                }
                specs.push(spec);
            }
            specs
        }
        Some(_) => return Err("swarm_batch argument 'items' must be an array".to_string()),
    };
    match op {
        SwarmOp::Submit => {
            if key.is_none() {
                return Err("swarm_batch submit requires a non-empty 'key'".to_string());
            }
            if items.is_empty() {
                return Err("swarm_batch submit requires at least one item".to_string());
            }
        }
        SwarmOp::Status | SwarmOp::Results | SwarmOp::Retry | SwarmOp::Cancel | SwarmOp::Drain => {
            if key.is_none() {
                return Err(format!(
                    "swarm_batch {} requires a non-empty 'key'",
                    op.as_str()
                ));
            }
        }
        SwarmOp::List => {}
    }
    Ok(SwarmRequest {
        op,
        key,
        items,
        concurrency,
        max_retries,
        item,
        limit,
        timeout_ms,
    })
}

// ── Deterministic identity ──────────────────────────────────────────────────

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Stable fingerprint of a batch definition, used to accept an idempotent
/// replay and refuse a conflicting re-use of the same key.
fn spec_hash(items: &[SwarmItemSpec]) -> String {
    let mut buffer = String::new();
    for item in items {
        for field in [
            item.id.as_str(),
            item.title.as_str(),
            item.task.as_str(),
            item.context.as_str(),
            item.kind.as_str(),
        ] {
            buffer.push_str(&field.len().to_string());
            buffer.push(':');
            buffer.push_str(field);
            buffer.push('|');
        }
        // Only a pin contributes, so batches created before per-item model
        // selection keep their hash and still replay idempotently.
        for (tag, pin) in [
            ("provider", item.provider.as_deref()),
            ("model", item.model.as_deref()),
        ] {
            if let Some(pin) = pin {
                buffer.push_str(tag);
                buffer.push(':');
                buffer.push_str(&pin.len().to_string());
                buffer.push(':');
                buffer.push_str(pin);
                buffer.push('|');
            }
        }
        buffer.push('\n');
    }
    format!("{:016x}", fnv1a64(buffer.as_bytes()))
}

fn batch_id(project_dir: &str, thread_id: &str, key: &str) -> String {
    format!(
        "swarm-{:016x}",
        fnv1a64(format!("{project_dir}\0{thread_id}\0{key}").as_bytes())
    )
}

fn normalize_concurrency(raw: Option<u32>) -> u32 {
    match raw {
        None | Some(0) => DEFAULT_CONCURRENCY,
        Some(value) => value.clamp(1, MAX_CONCURRENCY),
    }
}

fn normalize_max_retries(raw: Option<u32>) -> u32 {
    raw.unwrap_or(0).min(MAX_RETRIES)
}

fn new_batch(
    project_dir: &str,
    thread_id: &str,
    key: &str,
    hash: &str,
    concurrency: u32,
    max_retries: u32,
    specs: &[SwarmItemSpec],
    now: i64,
) -> SwarmBatch {
    SwarmBatch {
        id: batch_id(project_dir, thread_id, key),
        key: key.to_string(),
        project_dir: project_dir.to_string(),
        thread_id: thread_id.to_string(),
        spec_hash: hash.to_string(),
        concurrency,
        max_retries,
        cancelled: false,
        created_at_ms: now,
        updated_at_ms: now,
        items: specs
            .iter()
            .enumerate()
            .map(|(index, spec)| SwarmItem {
                index,
                id: spec.id.clone(),
                title: spec.title.clone(),
                task: spec.task.clone(),
                context: spec.context.clone(),
                kind: spec.kind.clone(),
                provider: spec.provider.clone(),
                model: spec.model.clone(),
                state: ItemState::Queued,
                attempts: 0,
                task_id: None,
                dispatch_id: None,
                sub_agent_id: None,
                summary: None,
                error: None,
                changed_files: Vec::new(),
                updated_at_ms: now,
            })
            .collect(),
    }
}

// ── Store ───────────────────────────────────────────────────────────────────

/// Durable storage for batches. The production implementation is
/// [`SqliteSwarmStore`]; tests use [`MemorySwarmStore`].
///
/// Every lookup is scoped by `(project_dir, thread_id, key)`: a batch created
/// by one thread is invisible to another thread of the same project.
pub trait SwarmStore {
    fn find_batch(
        &self,
        project_dir: &str,
        thread_id: &str,
        key: &str,
    ) -> Result<Option<SwarmBatch>, String>;
    /// Thread that owns `key` in this project (any thread), used to reject a
    /// cross-thread lookup with an explicit error instead of "not found".
    fn batch_owner(&self, project_dir: &str, key: &str) -> Result<Option<String>, String>;
    fn insert_batch(&self, batch: &SwarmBatch) -> Result<(), String>;
    fn save_batch(&self, batch: &SwarmBatch) -> Result<(), String>;
    fn list_batches(
        &self,
        project_dir: &str,
        thread_id: &str,
        limit: usize,
    ) -> Result<Vec<SwarmBatch>, String>;
}

const SWARM_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS aleph_swarm_batches (
  id TEXT PRIMARY KEY,
  project_dir TEXT NOT NULL,
  thread_id TEXT NOT NULL,
  batch_key TEXT NOT NULL,
  spec_hash TEXT NOT NULL,
  concurrency INTEGER NOT NULL,
  max_retries INTEGER NOT NULL,
  cancelled INTEGER NOT NULL DEFAULT 0,
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL,
  UNIQUE(project_dir, thread_id, batch_key)
);
CREATE TABLE IF NOT EXISTS aleph_swarm_items (
  batch_id TEXT NOT NULL,
  idx INTEGER NOT NULL,
  item_key TEXT NOT NULL,
  title TEXT NOT NULL,
  task TEXT NOT NULL,
  context TEXT NOT NULL,
  kind TEXT NOT NULL,
  provider TEXT,
  model TEXT,
  state TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  task_id TEXT,
  dispatch_id TEXT,
  sub_agent_id TEXT,
  summary TEXT,
  error TEXT,
  changed_files_json TEXT NOT NULL DEFAULT '[]',
  updated_at_ms INTEGER NOT NULL,
  PRIMARY KEY (batch_id, idx)
);
CREATE INDEX IF NOT EXISTS aleph_swarm_batches_project
  ON aleph_swarm_batches(project_dir, thread_id, updated_at_ms DESC);
";

/// SQLite-backed store in the user-global Aleph database. Owns its own
/// `aleph_swarm_*` tables; `supervision.rs` is not modified.
pub struct SqliteSwarmStore {
    app: tauri::AppHandle,
}

impl SqliteSwarmStore {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }

    fn conn(&self) -> Result<crate::db::DbPooledConn, String> {
        let conn = crate::db::get_global_db_connection(&self.app)?;
        ensure_swarm_schema(&conn)?;
        Ok(conn)
    }
}

/// Create the swarm tables, upgrading a pre-thread-scoping database.
///
/// The first version of these tables had no `thread_id` and a
/// `UNIQUE(project_dir, batch_key)` constraint. The rebuild keeps every row
/// (legacy rows get `thread_id = ''`, so no thread can address them) and
/// replaces the constraint with `UNIQUE(project_dir, thread_id, batch_key)`.
fn ensure_swarm_schema(conn: &rusqlite::Connection) -> Result<(), String> {
    let mut probe = conn
        .prepare("PRAGMA table_info(aleph_swarm_batches)")
        .map_err(|e| e.to_string())?;
    let existing: Vec<String> = probe
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|e| e.to_string())?;
    drop(probe);
    if existing.is_empty() || existing.iter().any(|name| name == "thread_id") {
        conn.execute_batch(SWARM_SCHEMA)
            .map_err(|e| e.to_string())?;
        return ensure_item_model_columns(conn);
    }
    let migration = format!(
        "BEGIN;
         DROP INDEX IF EXISTS aleph_swarm_batches_project;
         ALTER TABLE aleph_swarm_batches RENAME TO aleph_swarm_batches_legacy;
         ALTER TABLE aleph_swarm_items RENAME TO aleph_swarm_items_legacy;
         {SWARM_SCHEMA}
         INSERT INTO aleph_swarm_batches
           (id, project_dir, thread_id, batch_key, spec_hash, concurrency,
            max_retries, cancelled, created_at_ms, updated_at_ms)
           SELECT id, project_dir, '', batch_key, spec_hash, concurrency,
                  max_retries, cancelled, created_at_ms, updated_at_ms
           FROM aleph_swarm_batches_legacy;
         INSERT INTO aleph_swarm_items
           (batch_id, idx, item_key, title, task, context, kind, provider, model,
            state, attempts, task_id, dispatch_id, sub_agent_id, summary, error,
            changed_files_json, updated_at_ms)
           SELECT batch_id, idx, item_key, title, task, context, kind, NULL, NULL,
                  state, attempts, task_id, dispatch_id, sub_agent_id, summary,
                  error, changed_files_json, updated_at_ms
           FROM aleph_swarm_items_legacy;
         DROP TABLE aleph_swarm_batches_legacy;
         DROP TABLE aleph_swarm_items_legacy;
         COMMIT;"
    );
    if let Err(error) = conn.execute_batch(&migration) {
        // Never hand a connection with an open transaction back to the pool.
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(error.to_string());
    }
    ensure_item_model_columns(conn)
}

/// Additive upgrade for databases created before swarm items carried an
/// optional provider/model pin. Runs after the create/rebuild above.
fn ensure_item_model_columns(conn: &rusqlite::Connection) -> Result<(), String> {
    let mut probe = conn
        .prepare("PRAGMA table_info(aleph_swarm_items)")
        .map_err(|e| e.to_string())?;
    let existing: Vec<String> = probe
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|e| e.to_string())?;
    drop(probe);
    for column in ["provider", "model"] {
        if !existing.iter().any(|name| name == column) {
            conn.execute(
                &format!("ALTER TABLE aleph_swarm_items ADD COLUMN {column} TEXT"),
                [],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn load_items(conn: &rusqlite::Connection, batch_id: &str) -> Result<Vec<SwarmItem>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT idx, item_key, title, task, context, kind, provider, model,
                    state, attempts, task_id, dispatch_id, sub_agent_id, summary,
                    error, changed_files_json, updated_at_ms
             FROM aleph_swarm_items WHERE batch_id = ?1 ORDER BY idx ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![batch_id], |row| {
            let state: String = row.get(8)?;
            let files: String = row.get(15)?;
            Ok(SwarmItem {
                index: row.get::<_, i64>(0)? as usize,
                id: row.get(1)?,
                title: row.get(2)?,
                task: row.get(3)?,
                context: row.get(4)?,
                kind: row.get(5)?,
                provider: row.get(6)?,
                model: row.get(7)?,
                state: ItemState::parse(&state).unwrap_or(ItemState::Failed),
                attempts: row.get::<_, i64>(9)? as u32,
                task_id: row.get(10)?,
                dispatch_id: row.get(11)?,
                sub_agent_id: row.get(12)?,
                summary: row.get(13)?,
                error: row.get(14)?,
                changed_files: serde_json::from_str(&files).unwrap_or_default(),
                updated_at_ms: row.get(16)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

fn insert_item(
    tx: &rusqlite::Transaction<'_>,
    batch_id: &str,
    item: &SwarmItem,
) -> Result<(), String> {
    let files = serde_json::to_string(&item.changed_files).unwrap_or_else(|_| "[]".to_string());
    tx.execute(
        "INSERT INTO aleph_swarm_items
           (batch_id, idx, item_key, title, task, context, kind, provider, model,
            state, attempts, task_id, dispatch_id, sub_agent_id, summary, error,
            changed_files_json, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            batch_id,
            item.index as i64,
            &item.id,
            &item.title,
            &item.task,
            &item.context,
            &item.kind,
            &item.provider,
            &item.model,
            item.state.as_str(),
            i64::from(item.attempts),
            &item.task_id,
            &item.dispatch_id,
            &item.sub_agent_id,
            &item.summary,
            &item.error,
            files,
            item.updated_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn update_item(
    tx: &rusqlite::Transaction<'_>,
    batch_id: &str,
    item: &SwarmItem,
) -> Result<(), String> {
    let files = serde_json::to_string(&item.changed_files).unwrap_or_else(|_| "[]".to_string());
    tx.execute(
        "UPDATE aleph_swarm_items
         SET item_key = ?3, title = ?4, task = ?5, context = ?6, kind = ?7,
             provider = ?8, model = ?9, state = ?10, attempts = ?11, task_id = ?12,
             dispatch_id = ?13, sub_agent_id = ?14, summary = ?15, error = ?16,
             changed_files_json = ?17, updated_at_ms = ?18
         WHERE batch_id = ?1 AND idx = ?2",
        params![
            batch_id,
            item.index as i64,
            &item.id,
            &item.title,
            &item.task,
            &item.context,
            &item.kind,
            &item.provider,
            &item.model,
            item.state.as_str(),
            i64::from(item.attempts),
            &item.task_id,
            &item.dispatch_id,
            &item.sub_agent_id,
            &item.summary,
            &item.error,
            files,
            item.updated_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

impl SwarmStore for SqliteSwarmStore {
    fn find_batch(
        &self,
        project_dir: &str,
        thread_id: &str,
        key: &str,
    ) -> Result<Option<SwarmBatch>, String> {
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT id, project_dir, thread_id, batch_key, spec_hash, concurrency,
                        max_retries, cancelled, created_at_ms, updated_at_ms
                 FROM aleph_swarm_batches
                 WHERE project_dir = ?1 AND thread_id = ?2 AND batch_key = ?3",
                params![project_dir, thread_id, key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)? as u32,
                        row.get::<_, i64>(6)? as u32,
                        row.get::<_, i64>(7)? != 0,
                        row.get::<_, i64>(8)?,
                        row.get::<_, i64>(9)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((
            id,
            project_dir,
            thread_id,
            key,
            spec_hash,
            concurrency,
            max_retries,
            cancelled,
            created_at_ms,
            updated_at_ms,
        )) = row
        else {
            return Ok(None);
        };
        let items = load_items(&conn, &id)?;
        Ok(Some(SwarmBatch {
            id,
            key,
            project_dir,
            thread_id,
            spec_hash,
            concurrency,
            max_retries,
            cancelled,
            created_at_ms,
            updated_at_ms,
            items,
        }))
    }

    fn batch_owner(&self, project_dir: &str, key: &str) -> Result<Option<String>, String> {
        let conn = self.conn()?;
        conn.query_row(
            "SELECT thread_id FROM aleph_swarm_batches
             WHERE project_dir = ?1 AND batch_key = ?2
             ORDER BY updated_at_ms DESC LIMIT 1",
            params![project_dir, key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    fn insert_batch(&self, batch: &SwarmBatch) -> Result<(), String> {
        let mut conn = self.conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO aleph_swarm_batches
               (id, project_dir, thread_id, batch_key, spec_hash, concurrency,
                max_retries, cancelled, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                &batch.id,
                &batch.project_dir,
                &batch.thread_id,
                &batch.key,
                &batch.spec_hash,
                i64::from(batch.concurrency),
                i64::from(batch.max_retries),
                i64::from(batch.cancelled),
                batch.created_at_ms,
                batch.updated_at_ms
            ],
        )
        .map_err(|e| e.to_string())?;
        for item in &batch.items {
            insert_item(&tx, &batch.id, item)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn save_batch(&self, batch: &SwarmBatch) -> Result<(), String> {
        let mut conn = self.conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let changed = tx
            .execute(
                "UPDATE aleph_swarm_batches
                 SET concurrency = ?2, max_retries = ?3, cancelled = ?4, updated_at_ms = ?5
                 WHERE id = ?1",
                params![
                    &batch.id,
                    i64::from(batch.concurrency),
                    i64::from(batch.max_retries),
                    i64::from(batch.cancelled),
                    batch.updated_at_ms
                ],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("swarm batch '{}' is missing", batch.id));
        }
        for item in &batch.items {
            update_item(&tx, &batch.id, item)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn list_batches(
        &self,
        project_dir: &str,
        thread_id: &str,
        limit: usize,
    ) -> Result<Vec<SwarmBatch>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, project_dir, thread_id, batch_key, spec_hash, concurrency,
                        max_retries, cancelled, created_at_ms, updated_at_ms
                 FROM aleph_swarm_batches
                 WHERE project_dir = ?1 AND thread_id = ?2
                 ORDER BY updated_at_ms DESC, created_at_ms DESC
                 LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![project_dir, thread_id, limit as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)? as u32,
                    row.get::<_, i64>(6)? as u32,
                    row.get::<_, i64>(7)? != 0,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut batches = Vec::new();
        for row in rows {
            let (
                id,
                project_dir,
                thread_id,
                key,
                spec_hash,
                concurrency,
                max_retries,
                cancelled,
                created_at_ms,
                updated_at_ms,
            ) = row.map_err(|e| e.to_string())?;
            let items = load_items(&conn, &id)?;
            batches.push(SwarmBatch {
                id,
                key,
                project_dir,
                thread_id,
                spec_hash,
                concurrency,
                max_retries,
                cancelled,
                created_at_ms,
                updated_at_ms,
                items,
            });
        }
        Ok(batches)
    }
}

/// In-memory store used by the deterministic scheduler tests.
#[derive(Default)]
pub struct MemorySwarmStore {
    batches: std::sync::Mutex<Vec<SwarmBatch>>,
}

impl SwarmStore for MemorySwarmStore {
    fn find_batch(
        &self,
        project_dir: &str,
        thread_id: &str,
        key: &str,
    ) -> Result<Option<SwarmBatch>, String> {
        let batches = self.batches.lock().map_err(|_| "memory store poisoned")?;
        Ok(batches
            .iter()
            .find(|batch| {
                batch.project_dir == project_dir && batch.thread_id == thread_id && batch.key == key
            })
            .cloned())
    }

    fn batch_owner(&self, project_dir: &str, key: &str) -> Result<Option<String>, String> {
        let batches = self.batches.lock().map_err(|_| "memory store poisoned")?;
        Ok(batches
            .iter()
            .find(|batch| batch.project_dir == project_dir && batch.key == key)
            .map(|batch| batch.thread_id.clone()))
    }

    fn insert_batch(&self, batch: &SwarmBatch) -> Result<(), String> {
        let mut batches = self.batches.lock().map_err(|_| "memory store poisoned")?;
        if batches.iter().any(|existing| {
            existing.project_dir == batch.project_dir
                && existing.thread_id == batch.thread_id
                && existing.key == batch.key
        }) {
            return Err(format!("swarm_batch key '{}' already exists", batch.key));
        }
        batches.push(batch.clone());
        Ok(())
    }

    fn save_batch(&self, batch: &SwarmBatch) -> Result<(), String> {
        let mut batches = self.batches.lock().map_err(|_| "memory store poisoned")?;
        let slot = batches
            .iter_mut()
            .find(|existing| existing.id == batch.id)
            .ok_or_else(|| format!("swarm batch '{}' is missing", batch.id))?;
        *slot = batch.clone();
        Ok(())
    }

    fn list_batches(
        &self,
        project_dir: &str,
        thread_id: &str,
        limit: usize,
    ) -> Result<Vec<SwarmBatch>, String> {
        let batches = self.batches.lock().map_err(|_| "memory store poisoned")?;
        let mut rows: Vec<SwarmBatch> = batches
            .iter()
            .filter(|batch| batch.project_dir == project_dir && batch.thread_id == thread_id)
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
        });
        rows.truncate(limit);
        Ok(rows)
    }
}

// ── Host boundary (supervision board + worker cancel) ───────────────────────

/// One dispatch row as read from the supervision board.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DispatchEntry {
    pub id: String,
    pub sub_agent_id: String,
    pub status: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub changed_files: Vec<String>,
}

/// One supervised task as read from the supervision board.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskEntry {
    pub status: String,
    /// Newest dispatch first (same order as `supervision_board`).
    pub dispatches: Vec<DispatchEntry>,
}

/// Task-id keyed view of the supervision board.
pub type BoardView = HashMap<String, TaskEntry>;

/// What the scheduler needs from the rest of Aleph.
pub trait SwarmHost {
    /// Read the current supervision board. Reconciliation matches items by
    /// their stored task id, so the project filter is intentionally not used.
    fn board(&self, project_dir: &str) -> Result<BoardView, String>;
    /// Ask a running worker to stop; returns whether a live control was found.
    fn cancel(&self, sub_agent_id: &str) -> bool;
}

/// Production host: the public `supervision_board` command and the runner's
/// cancel signal. `supervision.rs` is read/cancelled through its existing
/// public surface only.
pub struct SupervisionHost {
    app: tauri::AppHandle,
}

impl SupervisionHost {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }
}

impl SwarmHost for SupervisionHost {
    fn board(&self, _project_dir: &str) -> Result<BoardView, String> {
        let board = crate::supervision::supervision_board(self.app.clone(), None)?;
        let mut view: BoardView = HashMap::new();
        for task in board.tasks {
            view.entry(task.id).or_insert_with(|| TaskEntry {
                status: task.status,
                dispatches: Vec::new(),
            });
        }
        for dispatch in board.dispatches {
            if let Some(entry) = view.get_mut(&dispatch.task_id) {
                entry.dispatches.push(DispatchEntry {
                    id: dispatch.id,
                    sub_agent_id: dispatch.sub_agent_id,
                    status: dispatch.status,
                    summary: dispatch.summary,
                    error: dispatch.error,
                    changed_files: dispatch.changed_files,
                });
            }
        }
        Ok(view)
    }

    fn cancel(&self, sub_agent_id: &str) -> bool {
        crate::swarm::runner::cancel_sub_agent(sub_agent_id)
    }
}

// ── Scheduler core ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct BatchCounts {
    total: usize,
    queued: usize,
    running: usize,
    done: usize,
    failed: usize,
    cancelled: usize,
}

fn batch_counts(batch: &SwarmBatch) -> BatchCounts {
    let mut counts = BatchCounts {
        total: batch.items.len(),
        ..BatchCounts::default()
    };
    for item in &batch.items {
        match item.state {
            ItemState::Queued => counts.queued += 1,
            ItemState::Running => counts.running += 1,
            ItemState::Done => counts.done += 1,
            ItemState::Failed => counts.failed += 1,
            ItemState::Cancelled => counts.cancelled += 1,
        }
    }
    counts
}

fn batch_status(batch: &SwarmBatch) -> &'static str {
    let counts = batch_counts(batch);
    if counts.running > 0 {
        "running"
    } else if counts.queued > 0 {
        "queued"
    } else if batch.cancelled {
        "cancelled"
    } else if counts.failed > 0 {
        "failed"
    } else if counts.cancelled > 0 {
        if counts.done == 0 {
            "cancelled"
        } else {
            "partial"
        }
    } else {
        "completed"
    }
}

fn counts_json(counts: &BatchCounts) -> Value {
    json!({
        "total": counts.total,
        "queued": counts.queued,
        "running": counts.running,
        "done": counts.done,
        "failed": counts.failed,
        "cancelled": counts.cancelled,
    })
}

fn item_json(item: &SwarmItem, include_results: bool) -> Value {
    let mut value = json!({
        "index": item.index,
        "id": item.id,
        "title": item.title,
        "kind": item.kind,
        "provider": item.provider,
        "model": item.model,
        "state": item.state.as_str(),
        "attempts": item.attempts,
        "task_id": item.task_id,
        "dispatch_id": item.dispatch_id,
        "sub_agent_id": item.sub_agent_id,
        "updated_at_ms": item.updated_at_ms,
    });
    if include_results {
        value["summary"] = json!(item.summary);
        value["error"] = json!(item.error);
        value["changed_files"] = json!(item.changed_files);
    }
    value
}

fn snapshot(batch: &SwarmBatch, idempotent_replay: bool, include_results: bool) -> Value {
    let counts = batch_counts(batch);
    json!({
        "batch_id": batch.id,
        "key": batch.key,
        "project_dir": batch.project_dir,
        "thread_id": batch.thread_id,
        "status": batch_status(batch),
        "idempotent_replay": idempotent_replay,
        "cancelled": batch.cancelled,
        "concurrency": batch.concurrency,
        "max_retries": batch.max_retries,
        "created_at_ms": batch.created_at_ms,
        "updated_at_ms": batch.updated_at_ms,
        "counts": counts_json(&counts),
        "items": batch.items.iter().map(|item| item_json(item, include_results)).collect::<Vec<_>>(),
    })
}

fn requeue_item(item: &mut SwarmItem, now: i64) {
    item.state = ItemState::Queued;
    item.task_id = None;
    item.dispatch_id = None;
    item.sub_agent_id = None;
    item.summary = None;
    item.error = None;
    item.changed_files.clear();
    item.updated_at_ms = now;
}

/// Settle one running item against the board. Returns whether the item changed.
fn reconcile_item(item: &mut SwarmItem, board: &BoardView, now: i64) -> bool {
    let Some(task_id) = item.task_id.as_deref() else {
        // The attempt marker was persisted but no task id was recorded: the
        // process stopped between "about to dispatch" and "dispatch returned".
        item.state = ItemState::Failed;
        item.error =
            Some("dispatch was interrupted before the supervised task was created".to_string());
        item.updated_at_ms = now;
        return true;
    };
    let Some(entry) = board.get(task_id) else {
        // Not visible in the supervision board window. Keeping the item running
        // is the honest answer; fabricating done/failed would corrupt results.
        return false;
    };
    let dispatch = item
        .dispatch_id
        .as_deref()
        .and_then(|id| entry.dispatches.iter().find(|dispatch| dispatch.id == id))
        .or_else(|| entry.dispatches.first());
    if let Some(dispatch) = dispatch {
        match dispatch.status.as_str() {
            "completed" => {
                item.state = ItemState::Done;
                item.summary = dispatch.summary.clone();
                item.error = None;
                item.changed_files = dispatch.changed_files.clone();
                item.updated_at_ms = now;
                true
            }
            "failed" => {
                item.state = ItemState::Failed;
                item.summary = dispatch.summary.clone();
                item.error = Some(
                    dispatch
                        .error
                        .clone()
                        .filter(|error| !error.trim().is_empty())
                        .unwrap_or_else(|| "worker failed".to_string()),
                );
                item.changed_files = dispatch.changed_files.clone();
                item.updated_at_ms = now;
                true
            }
            // running / paused (decision gate) / unknown: still active.
            _ => false,
        }
    } else {
        match entry.status.as_str() {
            "done" => {
                item.state = ItemState::Done;
                item.updated_at_ms = now;
                true
            }
            "failed" => {
                item.state = ItemState::Failed;
                item.error =
                    Some("supervised task failed before a dispatch was recorded".to_string());
                item.updated_at_ms = now;
                true
            }
            _ => false,
        }
    }
}

/// Reconcile running items with the supervision board and requeue retryable
/// failures. Persists only when something changed.
async fn reconcile_batch<S, H>(store: &S, host: &H, batch: &mut SwarmBatch) -> Result<(), String>
where
    S: SwarmStore + Sync,
    H: SwarmHost + Sync,
{
    let now = now_ms();
    let mut dirty = false;
    if batch
        .items
        .iter()
        .any(|item| item.state == ItemState::Running)
    {
        let board = host.board(&batch.project_dir)?;
        for item in batch
            .items
            .iter_mut()
            .filter(|item| item.state == ItemState::Running)
        {
            if reconcile_item(item, &board, now) {
                dirty = true;
            }
        }
    }
    if !batch.cancelled && batch.max_retries > 0 {
        for item in batch.items.iter_mut() {
            // Only worker failures that actually got dispatched are retried
            // automatically. A dispatch-start failure (permission denial, spawn
            // error) has no dispatch id and waits for an explicit retry.
            if item.state == ItemState::Failed
                && item.dispatch_id.is_some()
                && item.attempts <= batch.max_retries
            {
                requeue_item(item, now);
                dirty = true;
            }
        }
    }
    if dirty {
        batch.updated_at_ms = now;
        store.save_batch(batch)?;
    }
    Ok(())
}

/// Dispatch queued items while the batch has free concurrency slots.
///
/// Each attempt is persisted *before* the dispatch call so a crash between
/// "about to dispatch" and "dispatch returned" is visible to reconciliation as
/// an interrupted attempt rather than silently re-running work.
async fn pump<S, D, DFut>(store: &S, batch: &mut SwarmBatch, dispatch: &mut D) -> Result<(), String>
where
    S: SwarmStore + Sync,
    D: FnMut(SwarmItemSpec) -> DFut,
    DFut: Future<Output = Result<DispatchOutcome, String>> + Send,
{
    loop {
        if batch.cancelled {
            break;
        }
        let running = batch
            .items
            .iter()
            .filter(|item| item.state == ItemState::Running)
            .count() as u32;
        if running >= batch.concurrency {
            break;
        }
        let Some(index) = batch
            .items
            .iter()
            .position(|item| item.state == ItemState::Queued)
        else {
            break;
        };
        let now = now_ms();
        let spec = {
            let item = &mut batch.items[index];
            item.attempts += 1;
            item.state = ItemState::Running;
            item.task_id = None;
            item.dispatch_id = None;
            item.sub_agent_id = None;
            item.summary = None;
            item.error = None;
            item.changed_files.clear();
            item.updated_at_ms = now;
            SwarmItemSpec {
                id: item.id.clone(),
                title: item.title.clone(),
                task: item.task.clone(),
                context: item.context.clone(),
                kind: item.kind.clone(),
                provider: item.provider.clone(),
                model: item.model.clone(),
            }
        };
        batch.updated_at_ms = now;
        store.save_batch(batch)?;
        match dispatch(spec).await {
            Ok(outcome) => {
                let item = &mut batch.items[index];
                item.task_id = Some(outcome.task_id);
                item.dispatch_id = Some(outcome.dispatch_id);
                item.sub_agent_id = Some(outcome.sub_agent_id);
                item.updated_at_ms = now_ms();
            }
            Err(error) => {
                let item = &mut batch.items[index];
                item.state = ItemState::Failed;
                item.error = Some(error);
                item.task_id = None;
                item.dispatch_id = None;
                item.sub_agent_id = None;
                item.updated_at_ms = now_ms();
            }
        }
        batch.updated_at_ms = now_ms();
        store.save_batch(batch)?;
    }
    Ok(())
}

async fn reconcile_and_pump<S, H, D, DFut>(
    store: &S,
    host: &H,
    batch: &mut SwarmBatch,
    dispatch: &mut D,
) -> Result<(), String>
where
    S: SwarmStore + Sync,
    H: SwarmHost + Sync,
    D: FnMut(SwarmItemSpec) -> DFut,
    DFut: Future<Output = Result<DispatchOutcome, String>> + Send,
{
    reconcile_batch(store, host, batch).await?;
    pump(store, batch, dispatch).await
}

/// Look up a batch in this project+thread, rejecting a key owned by another
/// thread explicitly instead of reporting it as missing.
fn require_batch<S: SwarmStore>(
    store: &S,
    scope: &SwarmScope<'_>,
    key: &str,
) -> Result<SwarmBatch, String> {
    if let Some(batch) = store.find_batch(scope.project_dir, scope.thread_id, key)? {
        return Ok(batch);
    }
    if let Some(owner) = store.batch_owner(scope.project_dir, key)? {
        if owner != scope.thread_id {
            return Err(format!(
                "swarm_batch key '{key}' belongs to a different thread; batches are scoped by \
                 project directory and thread"
            ));
        }
    }
    Err(format!(
        "swarm_batch key '{key}' was not found in this project"
    ))
}

/// True when nothing is left to run: no queued and no running item.
fn batch_is_terminal(batch: &SwarmBatch) -> bool {
    batch
        .items
        .iter()
        .all(|item| !matches!(item.state, ItemState::Queued | ItemState::Running))
}

/// The bounded `drain` wait: the caller's timeout clamped to the library bounds
/// and to what is left of the script deadline, keeping a margin to return the
/// resumable snapshot before the script timeout fires.
fn effective_drain_timeout(requested: Option<u32>, deadline: Option<Instant>) -> Duration {
    let requested = Duration::from_millis(
        requested
            .map(u64::from)
            .unwrap_or(DEFAULT_DRAIN_MS)
            .clamp(MIN_DRAIN_MS, MAX_DRAIN_MS),
    );
    let Some(deadline) = deadline else {
        return requested;
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    requested.min(remaining.saturating_sub(SCRIPT_DEADLINE_MARGIN))
}

/// Wait until a worker lifecycle event arrives or `fallback` elapses.
///
/// Returns `false` when the event channel is closed, so the caller drops it and
/// falls back to the bounded wait.
async fn wait_for_worker_activity(
    events: &mut Option<tokio::sync::broadcast::Receiver<crate::event_bus::BusEvent>>,
    fallback: Duration,
) -> bool {
    let Some(receiver) = events.as_mut() else {
        tokio::time::sleep(fallback).await;
        return true;
    };
    let waited = tokio::time::timeout(fallback, async {
        loop {
            match receiver.recv().await {
                Ok(event) => {
                    if worker_event(&event) {
                        return true;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return true,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
            }
        }
    })
    .await;
    waited.unwrap_or(true)
}

/// True for the event families that can change a supervised worker's outcome.
fn worker_event(event: &crate::event_bus::BusEvent) -> bool {
    event.event.starts_with("supervision.") || event.event.starts_with("swarm.")
}

/// Execute one `swarm_batch` operation against a store, host and dispatcher.
///
/// This is the whole scheduler: [`handle_code_mode_call`] supplies the SQLite
/// store, the supervision host, and a dispatcher that invokes the Code Mode
/// host callback with `delegate_task`; the deterministic tests supply an
/// in-memory store, a fake host and a scripted dispatcher.
///
/// `scope` carries the Code Mode working directory, the caller's thread (batch
/// lookups are scoped by both) and the script deadline (`drain` never waits
/// past it).
pub async fn execute_op<S, H, D, DFut>(
    store: &S,
    host: &H,
    scope: SwarmScope<'_>,
    request: SwarmRequest,
    mut dispatch: D,
) -> Result<Value, String>
where
    S: SwarmStore + Sync,
    H: SwarmHost + Sync,
    D: FnMut(SwarmItemSpec) -> DFut,
    DFut: Future<Output = Result<DispatchOutcome, String>> + Send,
{
    match request.op {
        SwarmOp::List => {
            let limit = request.limit.unwrap_or(20).clamp(1, 50) as usize;
            let batches = store.list_batches(scope.project_dir, scope.thread_id, limit)?;
            let rows: Vec<Value> = batches
                .iter()
                .map(|batch| {
                    let counts = batch_counts(batch);
                    json!({
                        "batch_id": batch.id,
                        "key": batch.key,
                        "thread_id": batch.thread_id,
                        "status": batch_status(batch),
                        "cancelled": batch.cancelled,
                        "concurrency": batch.concurrency,
                        "max_retries": batch.max_retries,
                        "counts": counts_json(&counts),
                        "created_at_ms": batch.created_at_ms,
                        "updated_at_ms": batch.updated_at_ms,
                    })
                })
                .collect();
            Ok(json!({ "batches": rows }))
        }
        SwarmOp::Submit => {
            let key = request
                .key
                .clone()
                .ok_or("swarm_batch submit requires a non-empty 'key'")?;
            let concurrency = normalize_concurrency(request.concurrency);
            let max_retries = normalize_max_retries(request.max_retries);
            let hash = spec_hash(&request.items);
            let (mut batch, replay) = match store.find_batch(
                scope.project_dir,
                scope.thread_id,
                &key,
            )? {
                Some(mut existing) => {
                    if existing.spec_hash != hash {
                        return Err(format!(
                            "swarm_batch key '{key}' already exists with a different item definition; \
                             use a new key or submit the identical batch"
                        ));
                    }
                    if !existing.cancelled {
                        existing.concurrency = concurrency;
                        existing.max_retries = max_retries;
                        existing.updated_at_ms = now_ms();
                        store.save_batch(&existing)?;
                    }
                    (existing, true)
                }
                None => {
                    let batch = new_batch(
                        scope.project_dir,
                        scope.thread_id,
                        &key,
                        &hash,
                        concurrency,
                        max_retries,
                        &request.items,
                        now_ms(),
                    );
                    match store.insert_batch(&batch) {
                        Ok(()) => (batch, false),
                        Err(error) => {
                            // Lost a race with another submit for the same
                            // key: replay when identical, surface the error
                            // otherwise.
                            match store.find_batch(scope.project_dir, scope.thread_id, &key)? {
                                Some(existing) if existing.spec_hash == hash => (existing, true),
                                _ => return Err(error),
                            }
                        }
                    }
                }
            };
            reconcile_and_pump(store, host, &mut batch, &mut dispatch).await?;
            Ok(snapshot(&batch, replay, false))
        }
        SwarmOp::Status | SwarmOp::Results => {
            let key = request
                .key
                .ok_or("swarm_batch requires a non-empty 'key'")?;
            let mut batch = require_batch(store, &scope, &key)?;
            reconcile_and_pump(store, host, &mut batch, &mut dispatch).await?;
            Ok(snapshot(&batch, false, request.op == SwarmOp::Results))
        }
        SwarmOp::Retry => {
            let key = request
                .key
                .ok_or("swarm_batch requires a non-empty 'key'")?;
            let mut batch = require_batch(store, &scope, &key)?;
            if batch.cancelled {
                return Err(format!(
                    "swarm_batch '{key}' was cancelled; submit a new batch key to run remaining work"
                ));
            }
            // Settle first so a worker that just finished is not requeued.
            reconcile_batch(store, host, &mut batch).await?;
            let now = now_ms();
            let mut retried = 0usize;
            if let Some(target) = request.item.as_deref() {
                let item = batch
                    .items
                    .iter_mut()
                    .find(|item| item.id == target)
                    .ok_or_else(|| {
                        format!("swarm_batch item '{target}' was not found in batch '{key}'")
                    })?;
                if item.state != ItemState::Failed {
                    return Err(format!(
                        "swarm_batch item '{target}' is {}; retry only applies to failed items",
                        item.state.as_str()
                    ));
                }
                requeue_item(item, now);
                retried = 1;
            } else {
                for item in batch.items.iter_mut() {
                    if item.state == ItemState::Failed {
                        requeue_item(item, now);
                        retried += 1;
                    }
                }
            }
            if retried > 0 {
                batch.updated_at_ms = now;
                store.save_batch(&batch)?;
            }
            pump(store, &mut batch, &mut dispatch).await?;
            let mut value = snapshot(&batch, false, false);
            value["retried"] = json!(retried);
            Ok(value)
        }
        SwarmOp::Cancel => {
            let key = request
                .key
                .ok_or("swarm_batch requires a non-empty 'key'")?;
            let mut batch = require_batch(store, &scope, &key)?;
            reconcile_batch(store, host, &mut batch).await?;
            let now = now_ms();
            let mut cancelled_items = 0usize;
            if let Some(target) = request.item.as_deref() {
                let item = batch
                    .items
                    .iter_mut()
                    .find(|item| item.id == target)
                    .ok_or_else(|| {
                        format!("swarm_batch item '{target}' was not found in batch '{key}'")
                    })?;
                match item.state {
                    ItemState::Cancelled => {}
                    ItemState::Queued => {
                        item.state = ItemState::Cancelled;
                        item.error = Some("cancelled before dispatch".to_string());
                        item.updated_at_ms = now;
                        cancelled_items = 1;
                    }
                    ItemState::Running => {
                        if let Some(sub_agent_id) = item.sub_agent_id.as_deref() {
                            let _ = host.cancel(sub_agent_id);
                        }
                        item.state = ItemState::Cancelled;
                        item.error = Some("cancelled while running".to_string());
                        item.updated_at_ms = now;
                        cancelled_items = 1;
                    }
                    other => {
                        return Err(format!(
                            "swarm_batch item '{target}' is already {}; nothing to cancel",
                            other.as_str()
                        ))
                    }
                }
            } else {
                batch.cancelled = true;
                for item in batch.items.iter_mut() {
                    match item.state {
                        ItemState::Queued => {
                            item.state = ItemState::Cancelled;
                            item.error = Some("cancelled before dispatch".to_string());
                            item.updated_at_ms = now;
                            cancelled_items += 1;
                        }
                        ItemState::Running => {
                            if let Some(sub_agent_id) = item.sub_agent_id.as_deref() {
                                let _ = host.cancel(sub_agent_id);
                            }
                            item.state = ItemState::Cancelled;
                            item.error = Some("cancelled while running".to_string());
                            item.updated_at_ms = now;
                            cancelled_items += 1;
                        }
                        _ => {}
                    }
                }
            }
            batch.updated_at_ms = now;
            store.save_batch(&batch)?;
            // Cancelling a running item frees its slot: refill it in the same
            // call so the batch does not wait for another poll. A whole-batch
            // cancel leaves nothing to dispatch (the pump stops on `cancelled`).
            pump(store, &mut batch, &mut dispatch).await?;
            let mut value = snapshot(&batch, false, false);
            value["cancelled_items"] = json!(cancelled_items);
            Ok(value)
        }
        SwarmOp::Drain => {
            let key = request
                .key
                .ok_or("swarm_batch requires a non-empty 'key'")?;
            let mut batch = require_batch(store, &scope, &key)?;
            let timeout = effective_drain_timeout(request.timeout_ms, scope.deadline);
            let started = Instant::now();
            // Worker lifecycle events (`supervision.*`, `swarm.*`) wake the
            // loop immediately; the fallback wait bounds it if none arrives.
            let mut events = Some(crate::event_bus::subscribe());
            loop {
                // The dispatch callback is still in scope here, so finished
                // workers free their slots and queued items are started in the
                // same call - no script polling.
                reconcile_and_pump(store, host, &mut batch, &mut dispatch).await?;
                if batch_is_terminal(&batch) {
                    break;
                }
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    break;
                }
                if !wait_for_worker_activity(&mut events, remaining.min(DRAIN_FALLBACK)).await {
                    events = None;
                }
            }
            let pending = !batch_is_terminal(&batch);
            let mut value = snapshot(&batch, false, true);
            value["timed_out"] = json!(pending);
            // On timeout the durable batch is untouched: a later drain/status
            // continues from the board exactly where this call stopped.
            value["resumable"] = json!(pending);
            value["elapsed_ms"] = json!(started.elapsed().as_millis() as u64);
            Ok(value)
        }
    }
}

// ── Code Mode entry point ───────────────────────────────────────────────────

fn bound_preview(text: &str) -> String {
    let mut preview: String = text.chars().take(300).collect();
    if text.chars().count() > 300 {
        preview.push('…');
    }
    preview
}

/// Parse the JSON `delegate_task` returns into its three ids.
fn parse_dispatch_outcome(value: Value) -> Result<DispatchOutcome, String> {
    let parsed = match value {
        Value::String(text) => serde_json::from_str::<Value>(&text).map_err(|_| {
            format!(
                "delegate_task returned an unreadable result: {}",
                bound_preview(&text)
            )
        })?,
        other => other,
    };
    let task_id = parsed
        .get("task_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let dispatch_id = parsed
        .get("dispatch_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let sub_agent_id = parsed
        .get("sub_agent_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    match (task_id, dispatch_id, sub_agent_id) {
        (Some(task_id), Some(dispatch_id), Some(sub_agent_id)) => Ok(DispatchOutcome {
            task_id,
            dispatch_id,
            sub_agent_id,
        }),
        _ => Err(format!(
            "delegate_task did not return task_id/dispatch_id/sub_agent_id: {}",
            bound_preview(&parsed.to_string())
        )),
    }
}

/// Resolve the calling thread: the conversation thread of the active Code Mode
/// session, or the session id itself when lineage is unknown, or `local` when
/// there is no harness session (for example a plain IDE script run).
fn active_thread_id(app: &tauri::AppHandle) -> String {
    let Some(session) = crate::swarm::tools::active_tool_session() else {
        return "local".to_string();
    };
    if let Ok(conn) = crate::supervision::db_conn(app) {
        if let Some(thread) = crate::supervision::lineage::thread_for_run_conn(&conn, &session) {
            return thread;
        }
    }
    session
}

/// Handle one `haru.swarm` / `swarm_batch` call made inside a Code Mode script.
///
/// Every item dispatch invokes `call_tool("delegate_task", …)` — the callback
/// the Code Mode host provided — so each item is authorized by the host gate
/// and routed through the existing supervised delegate path in the caller's
/// session. The scheduler itself only stores batch state and reconciles against
/// the supervision board.
///
/// `deadline` is the script timeout; `op: "drain"` never waits past it (minus a
/// return margin) so the script can still surface the resumable batch state.
pub async fn handle_code_mode_call<F, Fut>(
    project_dir: &Path,
    args: Value,
    call_tool: &F,
    deadline: Option<Instant>,
) -> Result<Value, String>
where
    F: Fn(String, Value) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Value, String>> + Send,
{
    let request = parse_request(&args)?;
    let app = crate::agent::permission_store::app_handle()
        .ok_or_else(|| {
            "swarm_batch needs the Aleph app database, but no app handle is registered for this \
             run. Run the script from an agent session so batches are durable and routed through \
             delegate_task."
                .to_string()
        })?
        .clone();
    // An explicit per-item model is validated before the batch is created, so
    // a typo fails this call instead of failing the item after a dispatch.
    // Retries re-run the stored, already-validated spec and the delegate_task
    // path validates it again at dispatch time.
    if request.op == SwarmOp::Submit {
        let mut validated: HashSet<(Option<String>, Option<String>)> = HashSet::new();
        for item in &request.items {
            if item.provider.is_none() && item.model.is_none() {
                continue;
            }
            if !validated.insert((item.provider.clone(), item.model.clone())) {
                continue;
            }
            crate::swarm::persona_route::resolve_selection_for_tool(
                item.provider.as_deref(),
                item.model.as_deref(),
            )
            .map_err(|error| format!("swarm_batch item '{}': {error}", item.id))?;
        }
    }
    let thread_id = active_thread_id(&app);
    let store = SqliteSwarmStore::new(app.clone());
    let host = SupervisionHost::new(app);
    let project = project_dir.to_string_lossy().into_owned();
    let dispatch = move |spec: SwarmItemSpec| {
        let mut call_args = json!({
            "title": &spec.title,
            "task": &spec.task,
            "context": &spec.context,
            "kind": &spec.kind,
        });
        if let Some(provider) = spec.provider.as_deref() {
            call_args["provider"] = json!(provider);
        }
        if let Some(model) = spec.model.as_deref() {
            call_args["model"] = json!(model);
        }
        let call_tool = call_tool;
        async move {
            let raw = call_tool("delegate_task".to_string(), call_args).await?;
            parse_dispatch_outcome(raw)
        }
    };
    let scope = SwarmScope {
        project_dir: project.as_str(),
        thread_id: thread_id.as_str(),
        deadline,
    };
    execute_op(&store, &host, scope, request, dispatch).await
}

// ── Deterministic tests (5 / 25 / 50 / 100 item batches) ────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    const PROJECT: &str = "/tmp/aleph-swarm-test-project";
    const THREAD: &str = "thread-test";

    fn test_scope() -> SwarmScope<'static> {
        SwarmScope {
            project_dir: PROJECT,
            thread_id: THREAD,
            deadline: None,
        }
    }

    type BoxFut = Pin<Box<dyn Future<Output = Result<DispatchOutcome, String>> + Send>>;

    #[derive(Default)]
    struct SimState {
        next_id: u64,
        /// sub_agent_id -> item id for workers that are still running.
        active: HashMap<String, String>,
        /// item id -> attempts so far (scripted outcome lookup).
        attempts: HashMap<String, u32>,
        dispatched: Vec<(String, SwarmItemSpec)>,
        cancelled: Vec<String>,
        max_active: usize,
        board: BoardView,
        fail_dispatch_for: HashSet<String>,
    }

    impl SimState {
        fn running_count(&self) -> usize {
            self.active.len()
        }

        fn settle(
            &mut self,
            item_id: &str,
            success: bool,
            summary: &str,
            error: Option<&str>,
            files: Vec<String>,
        ) {
            let sub_agent_id = self
                .active
                .iter()
                .find(|(_, id)| id.as_str() == item_id)
                .map(|(sub, _)| sub.clone())
                .unwrap_or_else(|| panic!("item {item_id} is not running"));
            self.active.remove(&sub_agent_id);
            let (task_id, dispatch_id) = self
                .board
                .iter()
                .find_map(|(task_id, entry)| {
                    entry
                        .dispatches
                        .iter()
                        .find(|dispatch| dispatch.sub_agent_id == sub_agent_id)
                        .map(|dispatch| (task_id.clone(), dispatch.id.clone()))
                })
                .unwrap_or_else(|| panic!("no board dispatch for {sub_agent_id}"));
            let entry = self.board.get_mut(&task_id).expect("task entry");
            entry.status = if success { "done" } else { "failed" }.to_string();
            let dispatch = entry
                .dispatches
                .iter_mut()
                .find(|dispatch| dispatch.id == dispatch_id)
                .expect("dispatch entry");
            dispatch.status = if success { "completed" } else { "failed" }.to_string();
            dispatch.summary = if success {
                Some(summary.to_string())
            } else {
                None
            };
            dispatch.error = error.map(str::to_string);
            dispatch.changed_files = files;
        }

        fn running_item_ids(&self) -> Vec<String> {
            let mut ids: Vec<String> = self.active.values().cloned().collect();
            ids.sort();
            ids
        }
    }

    struct FakeHost {
        state: Arc<Mutex<SimState>>,
    }

    impl SwarmHost for FakeHost {
        fn board(&self, _project_dir: &str) -> Result<BoardView, String> {
            let state = self.state.lock().unwrap();
            Ok(state.board.clone())
        }

        fn cancel(&self, sub_agent_id: &str) -> bool {
            let mut state = self.state.lock().unwrap();
            state.cancelled.push(sub_agent_id.to_string());
            true
        }
    }

    /// Host that settles every running fake worker on each board read, so one
    /// `drain` call can finish a whole batch. With `fail_every > 0`, the first
    /// attempt of items where `index % fail_every == 3` fails.
    struct AutoHost {
        state: Arc<Mutex<SimState>>,
        fail_every: usize,
    }

    impl SwarmHost for AutoHost {
        fn board(&self, _project_dir: &str) -> Result<BoardView, String> {
            let mut state = self.state.lock().unwrap();
            for item_id in state.running_item_ids() {
                let index: usize = item_id.trim_start_matches("item-").parse().unwrap();
                let attempt = *state.attempts.get(&item_id).unwrap_or(&1);
                let fail = self.fail_every > 0 && index % self.fail_every == 3 && attempt == 1;
                if fail {
                    state.settle(&item_id, false, "", Some("boom"), Vec::new());
                } else {
                    state.settle(
                        &item_id,
                        true,
                        &format!("worker {index} done"),
                        None,
                        vec![format!("src/item-{index}.rs")],
                    );
                }
            }
            Ok(state.board.clone())
        }

        fn cancel(&self, sub_agent_id: &str) -> bool {
            let mut state = self.state.lock().unwrap();
            state.cancelled.push(sub_agent_id.to_string());
            true
        }
    }

    fn dispatcher(state: Arc<Mutex<SimState>>) -> impl FnMut(SwarmItemSpec) -> BoxFut {
        move |spec: SwarmItemSpec| {
            let state = Arc::clone(&state);
            Box::pin(async move {
                let mut sim = state.lock().unwrap();
                *sim.attempts.entry(spec.id.clone()).or_insert(0) += 1;
                if sim.fail_dispatch_for.contains(&spec.id) {
                    return Err(format!("delegate_task denied for {}", spec.id));
                }
                sim.next_id += 1;
                let n = sim.next_id;
                let task_id = format!("task-{n}");
                let dispatch_id = format!("dispatch-{n}");
                let sub_agent_id = format!("subagent-{n}");
                sim.board.insert(
                    task_id.clone(),
                    TaskEntry {
                        status: "running".to_string(),
                        dispatches: vec![DispatchEntry {
                            id: dispatch_id.clone(),
                            sub_agent_id: sub_agent_id.clone(),
                            status: "running".to_string(),
                            summary: None,
                            error: None,
                            changed_files: Vec::new(),
                        }],
                    },
                );
                sim.active.insert(sub_agent_id.clone(), spec.id.clone());
                sim.dispatched.push((spec.id.clone(), spec.clone()));
                sim.max_active = sim.max_active.max(sim.active.len());
                Ok(DispatchOutcome {
                    task_id,
                    dispatch_id,
                    sub_agent_id,
                })
            })
        }
    }

    fn submit_args(key: &str, total: usize, concurrency: u32, max_retries: u32) -> Value {
        let items: Vec<Value> = (0..total)
            .map(|index| {
                json!({
                    "id": format!("item-{index}"),
                    "title": format!("Task {index}"),
                    "task": format!("Do work for item {index}"),
                    "context": format!("batch context {index}"),
                    "kind": "edit",
                })
            })
            .collect();
        json!({
            "op": "submit",
            "key": key,
            "items": items,
            "concurrency": concurrency,
            "max_retries": max_retries,
        })
    }

    fn parse(value: Value) -> SwarmRequest {
        parse_request(&value).expect("valid request")
    }

    fn item_states(snapshot: &Value) -> Vec<String> {
        snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["state"].as_str().unwrap().to_string())
            .collect()
    }

    fn failed_pattern(index: usize) -> bool {
        index % 7 == 3
    }

    /// Deterministically settle every currently running fake worker using the
    /// `should_fail` script and return how many were settled.
    fn settle_all_running(
        sim: &Arc<Mutex<SimState>>,
        should_fail: &dyn Fn(usize, u32) -> bool,
    ) -> usize {
        let running = sim.lock().unwrap().running_item_ids();
        for item_id in &running {
            let index: usize = item_id
                .trim_start_matches("item-")
                .parse()
                .expect("item index");
            let attempt = *sim.lock().unwrap().attempts.get(item_id).unwrap_or(&1);
            let fail = should_fail(index, attempt);
            let files = vec![format!("src/item-{index}.rs")];
            let mut state = sim.lock().unwrap();
            if fail {
                state.settle(
                    item_id,
                    false,
                    "",
                    Some(&format!("worker {index} failed")),
                    Vec::new(),
                );
            } else {
                state.settle(item_id, true, &format!("worker {index} done"), None, files);
            }
        }
        running.len()
    }

    async fn call(
        store: &MemorySwarmStore,
        host: &FakeHost,
        sim: &Arc<Mutex<SimState>>,
        args: Value,
    ) -> Result<Value, String> {
        let request = parse(args);
        let mut dispatch = dispatcher(Arc::clone(sim));
        execute_op(store, host, test_scope(), request, &mut dispatch).await
    }

    /// Drive a batch through submit → settle/poll cycles until no queued or
    /// running items remain. Returns the final `results` snapshot.
    async fn drive_to_terminal(
        store: &MemorySwarmStore,
        host: &FakeHost,
        sim: &Arc<Mutex<SimState>>,
        key: &str,
        total: usize,
        concurrency: u32,
        max_retries: u32,
        should_fail: &dyn Fn(usize, u32) -> bool,
    ) -> Value {
        let submitted = call(
            store,
            host,
            sim,
            submit_args(key, total, concurrency, max_retries),
        )
        .await
        .expect("submit");
        assert_eq!(submitted["idempotent_replay"], false);
        assert_eq!(submitted["counts"]["total"], json!(total));
        assert!(
            submitted["counts"]["running"].as_u64().unwrap() <= u64::from(concurrency),
            "initial wave exceeds concurrency"
        );
        assert_eq!(
            submitted["counts"]["running"].as_u64().unwrap(),
            u64::from(concurrency.min(total as u32))
        );

        let mut polls = 0usize;
        loop {
            polls += 1;
            assert!(polls <= total + 8, "scheduler did not converge");
            let settled = settle_all_running(sim, should_fail);
            let status = call(store, host, sim, json!({ "op": "status", "key": key }))
                .await
                .expect("status");
            let running = status["counts"]["running"].as_u64().unwrap();
            let queued = status["counts"]["queued"].as_u64().unwrap();
            assert!(
                running <= u64::from(concurrency),
                "running {running} exceeds concurrency {concurrency}"
            );
            let sim_guard = sim.lock().unwrap();
            assert!(
                sim_guard.max_active <= concurrency as usize,
                "observed {} simultaneous workers for concurrency {concurrency}",
                sim_guard.max_active
            );
            assert_eq!(sim_guard.running_count() as u64, running);
            drop(sim_guard);
            if running == 0 && queued == 0 {
                break;
            }
            // A poll that settled nothing can only happen if retries ran out;
            // the loop guard catches a scheduler that never makes progress.
            let _ = settled;
        }
        call(store, host, sim, json!({ "op": "results", "key": key }))
            .await
            .expect("results")
    }

    fn assert_exact_results(
        results: &Value,
        total: usize,
        should_fail: &dyn Fn(usize, u32) -> bool,
        expected_attempts: impl Fn(usize) -> u32,
    ) {
        let items = results["items"].as_array().unwrap();
        assert_eq!(items.len(), total);
        let mut done = 0usize;
        let mut failed = 0usize;
        for (index, item) in items.iter().enumerate() {
            assert_eq!(item["index"], json!(index));
            assert_eq!(item["id"], json!(format!("item-{index}")));
            assert_eq!(item["title"], json!(format!("Task {index}")));
            let attempts = item["attempts"].as_u64().unwrap() as u32;
            assert_eq!(attempts, expected_attempts(index), "item {index} attempts");
            let last_attempt_fails = should_fail(index, attempts);
            if last_attempt_fails {
                failed += 1;
                assert_eq!(item["state"], "failed", "item {index}");
                assert_eq!(item["summary"], Value::Null, "item {index}");
                assert_eq!(item["error"], json!(format!("worker {index} failed")));
                assert_eq!(item["changed_files"], json!([]));
            } else {
                done += 1;
                assert_eq!(item["state"], "done", "item {index}");
                assert_eq!(item["summary"], json!(format!("worker {index} done")));
                assert_eq!(item["error"], Value::Null, "item {index}");
                assert_eq!(
                    item["changed_files"],
                    json!([format!("src/item-{index}.rs")])
                );
            }
            assert!(item["task_id"].as_str().unwrap().starts_with("task-"));
            assert!(item["dispatch_id"]
                .as_str()
                .unwrap()
                .starts_with("dispatch-"));
            assert!(item["sub_agent_id"]
                .as_str()
                .unwrap()
                .starts_with("subagent-"));
        }
        assert_eq!(results["counts"]["total"], json!(total));
        assert_eq!(results["counts"]["done"], json!(done));
        assert_eq!(results["counts"]["failed"], json!(failed));
        assert_eq!(results["counts"]["queued"], json!(0));
        assert_eq!(results["counts"]["running"], json!(0));
        assert_eq!(results["counts"]["cancelled"], json!(0));
        let expected_status = if failed == 0 { "completed" } else { "failed" };
        assert_eq!(results["status"], expected_status);
    }

    // ── protocol-facing validation ──────────────────────────────────────────

    #[test]
    fn parse_request_validates_ops_items_and_bounds() {
        let ok = parse_request(&submit_args("k", 5, 3, 1)).unwrap();
        assert_eq!(ok.op, SwarmOp::Submit);
        assert_eq!(ok.key.as_deref(), Some("k"));
        assert_eq!(ok.items.len(), 5);
        assert_eq!(ok.items[0].id, "item-0");
        assert_eq!(ok.concurrency, Some(3));

        // op may be omitted when items are present (submit shorthand).
        let shorthand = parse_request(&json!({
            "key": "k2",
            "items": [{ "task": "only task" }]
        }))
        .unwrap();
        assert_eq!(shorthand.op, SwarmOp::Submit);
        assert_eq!(shorthand.items[0].id, "#1");
        assert_eq!(shorthand.items[0].kind, "edit");

        assert!(parse_request(&json!({ "key": "k" })).is_err());
        assert!(parse_request(&json!({ "op": "explode", "key": "k" })).is_err());
        assert!(parse_request(&json!({ "op": "status" })).is_err());
        assert!(parse_request(&json!({ "op": "submit", "key": "k", "items": [] })).is_err());
        assert!(parse_request(&json!({ "op": "submit", "items": [{ "task": "x" }] })).is_err());
        assert!(parse_request(&json!({
            "op": "submit", "key": "k", "items": [{ "task": "" }]
        }))
        .is_err());
        assert!(parse_request(&json!({
            "op": "submit", "key": "k", "items": [{ "task": "x", "kind": "shell" }]
        }))
        .is_err());
        assert!(parse_request(&json!({
            "op": "submit", "key": "k",
            "items": [{ "task": "a", "id": "dup" }, { "task": "b", "id": "dup" }]
        }))
        .is_err());
        assert!(parse_request(&json!({
            "op": "submit", "key": "k", "items": [{ "task": "a", "extra": 1 }]
        }))
        .is_err());
        assert!(parse_request(&json!({
            "op": "status", "key": "k", "concurrency": -1
        }))
        .is_err());
        assert!(parse_request(&json!({ "op": "status", "key": "k", "bogus": 1 })).is_err());

        let models = parse_request(&json!({
            "op": "submit",
            "key": "models",
            "items": [
                { "task": "a", "provider": " OpenAI ", "model": " gpt-5.6-sol " },
                { "task": "b", "model": "claude-sonnet-4.5" },
                { "task": "c", "provider": "", "model": null },
                { "task": "d" }
            ]
        }))
        .unwrap();
        assert_eq!(models.items[0].provider.as_deref(), Some("openai"));
        assert_eq!(models.items[0].model.as_deref(), Some("gpt-5.6-sol"));
        assert_eq!(models.items[1].provider, None);
        assert_eq!(models.items[1].model.as_deref(), Some("claude-sonnet-4.5"));
        assert_eq!(models.items[2].provider, None);
        assert_eq!(models.items[2].model, None);
        assert_eq!(models.items[3].provider, None);
        assert_eq!(models.items[3].model, None);
        let too_long = "m".repeat(201);
        for bad in [
            json!({ "task": "x", "provider": 4 }),
            json!({ "task": "x", "model": ["gpt"] }),
            json!({ "task": "x", "model": too_long }),
        ] {
            assert!(
                parse_request(&json!({ "op": "submit", "key": "bad", "items": [bad] })).is_err(),
                "an invalid per-item model selection must be refused"
            );
        }

        let drain =
            parse_request(&json!({ "op": "drain", "key": "k", "timeout_ms": 500 })).unwrap();
        assert_eq!(drain.op, SwarmOp::Drain);
        assert_eq!(drain.timeout_ms, Some(500));
        assert_eq!(
            parse_request(&json!({ "op": "wait", "key": "k" }))
                .unwrap()
                .op,
            SwarmOp::Drain
        );
        assert!(parse_request(&json!({ "op": "drain" })).is_err());
        assert!(parse_request(&json!({ "op": "drain", "key": "k", "timeout_ms": -1 })).is_err());

        let too_many: Vec<Value> = (0..=MAX_BATCH_ITEMS)
            .map(|index| json!({ "task": format!("task {index}") }))
            .collect();
        let error = parse_request(&json!({
            "op": "submit", "key": "big", "items": too_many
        }))
        .unwrap_err();
        assert!(error.contains("at most 100"), "{error}");

        assert_eq!(normalize_concurrency(None), DEFAULT_CONCURRENCY);
        assert_eq!(normalize_concurrency(Some(0)), DEFAULT_CONCURRENCY);
        assert_eq!(normalize_concurrency(Some(3)), 3);
        assert_eq!(normalize_concurrency(Some(9_999)), MAX_CONCURRENCY);
        assert_eq!(normalize_max_retries(None), 0);
        assert_eq!(normalize_max_retries(Some(99)), MAX_RETRIES);
    }

    #[test]
    fn parse_request_accepts_only_explicit_micro_and_pure_kinds() {
        let submit = |kind: &str| {
            parse_request(&json!({
                "op": "submit", "key": "micro-k", "items": [{ "task": "t", "kind": kind }]
            }))
        };
        for kind in [
            "micro",
            "pure",
            "research:micro",
            "read:pure",
            "micro-read",
            "pure-plan",
            "micro:research",
            "plan:pure",
        ] {
            assert_eq!(submit(kind).unwrap().items[0].kind, kind, "{kind}");
        }
        // A marker is mandatory for micro: bare read/plan keep the delegate
        // schema, and a micro marker never upgrades an editing/review kind.
        for kind in [
            "read",
            "plan",
            "shell",
            "edit:micro",
            "verify:micro",
            "pr:pure",
            "bug:micro",
            "micro:edit",
        ] {
            assert!(submit(kind).is_err(), "{kind} must be refused");
        }
        assert!(is_allowed_kind("edit"));
        assert!(is_allowed_kind("Micro"));
        assert!(is_allowed_kind("RESEARCH:micro"));
        assert!(!is_allowed_kind("read"));
        assert!(!is_allowed_kind(""));
        // Ordinary kinds keep the full profile; only marked kinds are micro.
        assert!(crate::swarm::micro::MicroProfile::for_kind("research").is_none());
        assert!(crate::swarm::micro::MicroProfile::for_kind("research:micro").is_some());
    }

    #[test]
    fn spec_hash_is_stable_and_sensitive_to_every_field() {
        let base = vec![SwarmItemSpec {
            id: "a".into(),
            title: "t".into(),
            task: "do".into(),
            context: "ctx".into(),
            kind: "edit".into(),
            provider: Some("openai".into()),
            model: Some("gpt-5.6-sol".into()),
        }];
        let mut changed = base.clone();
        changed[0].task = "do something else".into();
        assert_eq!(spec_hash(&base), spec_hash(&base.clone()));
        assert_ne!(spec_hash(&base), spec_hash(&changed));
        let mut changed_model = base.clone();
        changed_model[0].model = Some("gpt-5.6-mini".into());
        assert_ne!(
            spec_hash(&base),
            spec_hash(&changed_model),
            "a different worker model is a different batch definition"
        );
        let mut changed_provider = base.clone();
        changed_provider[0].provider = Some("anthropic".into());
        assert_ne!(
            spec_hash(&base),
            spec_hash(&changed_provider),
            "a different worker provider is a different batch definition"
        );
        let mut unpinned = base.clone();
        unpinned[0].provider = None;
        unpinned[0].model = None;
        assert_ne!(
            spec_hash(&base),
            spec_hash(&unpinned),
            "a pinned item is a different definition from an inherited one"
        );
        assert_eq!(
            batch_id(PROJECT, THREAD, "k"),
            batch_id(PROJECT, THREAD, "k")
        );
        assert_ne!(
            batch_id(PROJECT, THREAD, "k"),
            batch_id(PROJECT, THREAD, "other")
        );
        assert_ne!(
            batch_id(PROJECT, THREAD, "k"),
            batch_id("/elsewhere", THREAD, "k")
        );
        assert_ne!(
            batch_id(PROJECT, THREAD, "k"),
            batch_id(PROJECT, "other-thread", "k")
        );
    }

    // ── idempotency ─────────────────────────────────────────────────────────

    #[tokio::test]
    async fn submit_is_idempotent_and_rejects_conflicting_reuse_of_a_key() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let args = submit_args("idem-key", 5, 3, 0);
        let first = call(&store, &host, &sim, args.clone()).await.unwrap();
        assert_eq!(first["idempotent_replay"], false);
        assert_eq!(first["counts"]["running"], 3);
        assert_eq!(first["counts"]["queued"], 2);
        assert_eq!(sim.lock().unwrap().dispatched.len(), 3);

        let replay = call(&store, &host, &sim, args.clone()).await.unwrap();
        assert_eq!(replay["idempotent_replay"], true);
        assert_eq!(replay["batch_id"], first["batch_id"]);
        assert_eq!(replay["counts"], first["counts"]);
        assert_eq!(
            sim.lock().unwrap().dispatched.len(),
            3,
            "replay must not dispatch more workers"
        );

        let mut conflicting = args.clone();
        conflicting["items"][0]["task"] = json!("A different task for item 0");
        let error = call(&store, &host, &sim, conflicting).await.unwrap_err();
        assert!(error.contains("different item definition"), "{error}");
        assert_eq!(sim.lock().unwrap().dispatched.len(), 3);

        // The same key in a different project is a different batch.
        let request = parse(submit_args("idem-key", 2, 1, 0));
        let mut dispatch = dispatcher(Arc::clone(&sim));
        let other_scope = SwarmScope {
            project_dir: "/tmp/other-project",
            thread_id: THREAD,
            deadline: None,
        };
        let other = execute_op(&store, &host, other_scope, request, &mut dispatch)
            .await
            .unwrap();
        assert_ne!(other["batch_id"], first["batch_id"]);
        assert_eq!(other["idempotent_replay"], false);
    }

    // ── 5 / 25 / 50 / 100 deterministic batch tests ─────────────────────────

    #[tokio::test]
    async fn batch_of_5_reconciles_exactly_with_bounded_concurrency() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let concurrency = 3;
        let should_fail = |index: usize, _attempt: u32| failed_pattern(index);
        let results = drive_to_terminal(
            &store,
            &host,
            &sim,
            "batch-5",
            5,
            concurrency,
            0,
            &should_fail,
        )
        .await;
        assert_exact_results(&results, 5, &should_fail, |_| 1);
        let sim = sim.lock().unwrap();
        assert_eq!(sim.dispatched.len(), 5);
        assert_eq!(sim.max_active, concurrency as usize);
        assert!(sim.cancelled.is_empty());
    }

    #[tokio::test]
    async fn batch_of_25_runs_past_twenty_items_and_reconciles_exactly() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let concurrency = 5;
        let should_fail = |index: usize, _attempt: u32| failed_pattern(index);
        let results = drive_to_terminal(
            &store,
            &host,
            &sim,
            "batch-25",
            25,
            concurrency,
            0,
            &should_fail,
        )
        .await;
        assert!(25 > 20, "test must exercise a batch larger than 20");
        assert_exact_results(&results, 25, &should_fail, |_| 1);
        let failures = (0..25).filter(|index| failed_pattern(*index)).count();
        assert_eq!(failures, 4);
        {
            let state = sim.lock().unwrap();
            assert_eq!(state.dispatched.len(), 25);
            assert_eq!(state.max_active, concurrency as usize);
        }

        // Retry only the failed items, then settle the retried workers.
        let retried = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "batch-25" }),
        )
        .await
        .unwrap();
        assert_eq!(retried["retried"], 4);
        assert_eq!(retried["counts"]["failed"], 0);
        assert_eq!(retried["counts"]["running"], 4);
        assert_eq!(retried["counts"]["queued"], 0);
        assert_eq!(retried["counts"]["done"], 21);

        settle_all_running(&sim, &|_index, _attempt| false);
        let final_results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "batch-25" }),
        )
        .await
        .unwrap();
        assert_exact_results(&final_results, 25, &|_, _| false, |index| {
            if failed_pattern(index) {
                2
            } else {
                1
            }
        });
        assert_eq!(sim.lock().unwrap().dispatched.len(), 29);
    }

    #[tokio::test]
    async fn batch_of_50_reconciles_exactly_with_automatic_retry() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let concurrency = 7;
        // First attempt of every 7th item (index % 7 == 3) fails; the retry
        // succeeds. max_retries = 1 requeues automatically on reconcile.
        let should_fail = |index: usize, attempt: u32| failed_pattern(index) && attempt == 1;
        let results = drive_to_terminal(
            &store,
            &host,
            &sim,
            "batch-50",
            50,
            concurrency,
            1,
            &should_fail,
        )
        .await;
        let failures = (0..50).filter(|index| failed_pattern(*index)).count();
        assert_eq!(failures, 7);
        assert_eq!(results["status"], "completed");
        assert_exact_results(&results, 50, &|_, _| false, |index| {
            if failed_pattern(index) {
                2
            } else {
                1
            }
        });
        let sim = sim.lock().unwrap();
        assert_eq!(sim.dispatched.len(), 50 + failures);
        assert_eq!(sim.max_active, concurrency as usize);
    }

    #[tokio::test]
    async fn batch_of_100_reconciles_exactly_with_bounded_concurrency() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let concurrency = 9;
        let should_fail = |index: usize, _attempt: u32| failed_pattern(index);
        let results = drive_to_terminal(
            &store,
            &host,
            &sim,
            "batch-100",
            100,
            concurrency,
            0,
            &should_fail,
        )
        .await;
        assert_exact_results(&results, 100, &should_fail, |_| 1);
        let failures = (0..100).filter(|index| failed_pattern(*index)).count();
        assert_eq!(failures, 14);
        let sim = sim.lock().unwrap();
        assert_eq!(sim.dispatched.len(), 100);
        assert_eq!(sim.max_active, concurrency as usize);
    }

    #[tokio::test]
    async fn explicit_micro_and_pure_items_dispatch_with_their_exact_kind() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let submitted = call(
            &store,
            &host,
            &sim,
            json!({
                "op": "submit",
                "key": "micro-kinds",
                "concurrency": 3,
                "items": [
                    { "id": "item-0", "task": "count the words", "kind": "micro" },
                    { "id": "item-1", "task": "read the docs", "kind": "research:micro" },
                    { "id": "item-2", "task": "edit the file", "kind": "edit" },
                ],
            }),
        )
        .await
        .unwrap();
        assert_eq!(submitted["counts"]["running"], 3);
        {
            let state = sim.lock().unwrap();
            let kinds: Vec<&str> = state
                .dispatched
                .iter()
                .map(|(_, spec)| spec.kind.as_str())
                .collect();
            assert_eq!(kinds, vec!["micro", "research:micro", "edit"]);
        }
        settle_all_running(&sim, &|_, _| false);
        let results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "micro-kinds" }),
        )
        .await
        .unwrap();
        assert_eq!(results["status"], "completed");
        assert_eq!(results["counts"]["done"], 3);
        // The scheduler forwards the kind untouched; the supervised runner is
        // what turns it into a prompt-only (micro) or read-only (marked) worker.
        assert_eq!(results["items"][0]["kind"], "micro");
        assert_eq!(results["items"][1]["kind"], "research:micro");
        assert_eq!(results["items"][2]["kind"], "edit");
    }

    #[tokio::test]
    async fn one_status_call_reconciles_and_refills_every_free_slot() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        call(&store, &host, &sim, submit_args("refill", 10, 4, 0))
            .await
            .unwrap();
        // One poll settles the finished wave and refills every slot up to the
        // concurrency bound in the same call.
        settle_all_running(&sim, &|_, _| false);
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "refill" }),
        )
        .await
        .unwrap();
        assert_eq!(status["counts"]["done"], 4);
        assert_eq!(status["counts"]["running"], 4);
        assert_eq!(status["counts"]["queued"], 2);
        settle_all_running(&sim, &|_, _| false);
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "refill" }),
        )
        .await
        .unwrap();
        assert_eq!(status["counts"]["running"], 2);
        assert_eq!(status["counts"]["queued"], 0);
        // Without another poll the last wave would stay `running` in the batch
        // forever (the board keeps the truth); the next call settles it.
        settle_all_running(&sim, &|_, _| false);
        let results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "refill" }),
        )
        .await
        .unwrap();
        assert_eq!(results["status"], "completed");
        assert_eq!(results["counts"]["done"], 10);
    }

    // ── drain: event-driven pump inside one call ───────────────────────────

    #[tokio::test]
    async fn drain_runs_the_whole_batch_to_completion_in_one_call() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = AutoHost {
            state: Arc::clone(&sim),
            fail_every: 7,
        };
        let mut dispatch = dispatcher(Arc::clone(&sim));
        let submitted = execute_op(
            &store,
            &host,
            test_scope(),
            parse(submit_args("drain-all", 25, 5, 1)),
            &mut dispatch,
        )
        .await
        .unwrap();
        assert_eq!(submitted["counts"]["running"], 5);
        // One drain call reconciles, refills and settles until the batch is
        // terminal - no script polling and no model turn in between.
        let drained = execute_op(
            &store,
            &host,
            test_scope(),
            parse(json!({ "op": "drain", "key": "drain-all", "timeout_ms": 5000 })),
            &mut dispatch,
        )
        .await
        .unwrap();
        assert_eq!(drained["status"], "completed");
        assert_eq!(drained["counts"]["done"], 25);
        assert_eq!(drained["timed_out"], false);
        assert_eq!(drained["resumable"], false);
        assert_eq!(drained["thread_id"], THREAD);
        // 25 workers + the 4 automatic retries of the scripted failures.
        assert_eq!(sim.lock().unwrap().dispatched.len(), 29);
    }

    #[tokio::test]
    async fn drain_returns_resumable_state_when_the_timeout_expires() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        // This host never settles a worker.
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let mut dispatch = dispatcher(Arc::clone(&sim));
        execute_op(
            &store,
            &host,
            test_scope(),
            parse(submit_args("drain-timeout", 5, 2, 0)),
            &mut dispatch,
        )
        .await
        .unwrap();
        let started = Instant::now();
        let drained = execute_op(
            &store,
            &host,
            test_scope(),
            parse(json!({ "op": "drain", "key": "drain-timeout", "timeout_ms": 150 })),
            &mut dispatch,
        )
        .await
        .unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(100),
            "drain returned before its bounded wait"
        );
        assert_eq!(drained["timed_out"], true);
        assert_eq!(drained["resumable"], true);
        assert_eq!(drained["counts"]["running"], 2);
        assert_eq!(drained["counts"]["queued"], 3);
        // Nothing was lost: the durable batch resumes with a host that settles.
        let auto = AutoHost {
            state: Arc::clone(&sim),
            fail_every: 0,
        };
        let resumed = execute_op(
            &store,
            &auto,
            test_scope(),
            parse(json!({ "op": "drain", "key": "drain-timeout", "timeout_ms": 5000 })),
            &mut dispatch,
        )
        .await
        .unwrap();
        assert_eq!(resumed["status"], "completed");
        assert_eq!(resumed["counts"]["done"], 5);
        assert_eq!(resumed["timed_out"], false);
    }

    #[tokio::test]
    async fn drain_timeout_is_bounded_by_the_script_deadline() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let mut dispatch = dispatcher(Arc::clone(&sim));
        execute_op(
            &store,
            &host,
            test_scope(),
            parse(submit_args("drain-deadline", 5, 2, 0)),
            &mut dispatch,
        )
        .await
        .unwrap();
        let scope = SwarmScope {
            project_dir: PROJECT,
            thread_id: THREAD,
            deadline: Some(Instant::now() + Duration::from_millis(150)),
        };
        let started = Instant::now();
        let drained = execute_op(
            &store,
            &host,
            scope,
            parse(json!({ "op": "drain", "key": "drain-deadline", "timeout_ms": 60000 })),
            &mut dispatch,
        )
        .await
        .unwrap();
        // The return margin is larger than the deadline, so drain returns at
        // once with the resumable snapshot instead of waiting out 60 s.
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "drain ignored the script deadline"
        );
        assert_eq!(drained["timed_out"], true);
        assert_eq!(drained["counts"]["running"], 2);
    }

    // ── thread scoping ──────────────────────────────────────────────────────

    #[tokio::test]
    async fn batches_are_scoped_by_thread_and_cross_thread_access_is_rejected() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let mut dispatch = dispatcher(Arc::clone(&sim));
        let scope = |thread: &'static str| SwarmScope {
            project_dir: PROJECT,
            thread_id: thread,
            deadline: None,
        };
        let a = execute_op(
            &store,
            &host,
            scope("thread-a"),
            parse(submit_args("shared-key", 3, 2, 0)),
            &mut dispatch,
        )
        .await
        .unwrap();
        // The same key in another thread is an independent batch.
        let b = execute_op(
            &store,
            &host,
            scope("thread-b"),
            parse(submit_args("shared-key", 2, 1, 0)),
            &mut dispatch,
        )
        .await
        .unwrap();
        assert_ne!(a["batch_id"], b["batch_id"]);
        assert_eq!(a["thread_id"], "thread-a");
        assert_eq!(b["thread_id"], "thread-b");
        let only_a = execute_op(
            &store,
            &host,
            scope("thread-a"),
            parse(submit_args("only-a", 1, 1, 0)),
            &mut dispatch,
        )
        .await
        .unwrap();
        assert_eq!(only_a["thread_id"], "thread-a");
        // A key that exists only in thread-a is refused from thread-b.
        let error = execute_op(
            &store,
            &host,
            scope("thread-b"),
            parse(json!({ "op": "status", "key": "only-a" })),
            &mut dispatch,
        )
        .await
        .unwrap_err();
        assert!(error.contains("different thread"), "{error}");
        // Listing is scoped too.
        let listed_b = execute_op(
            &store,
            &host,
            scope("thread-b"),
            parse(json!({ "op": "list" })),
            &mut dispatch,
        )
        .await
        .unwrap();
        let mut keys_b: Vec<&str> = listed_b["batches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["key"].as_str().unwrap())
            .collect();
        keys_b.sort_unstable();
        assert_eq!(keys_b, vec!["shared-key"]);
        let listed_a = execute_op(
            &store,
            &host,
            scope("thread-a"),
            parse(json!({ "op": "list" })),
            &mut dispatch,
        )
        .await
        .unwrap();
        let mut keys_a: Vec<&str> = listed_a["batches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["key"].as_str().unwrap())
            .collect();
        keys_a.sort_unstable();
        assert_eq!(keys_a, vec!["only-a", "shared-key"]);
    }

    // ── retry / cancel / status / restart ───────────────────────────────────

    #[tokio::test]
    async fn retry_requeues_one_failed_item_or_the_whole_batch() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let should_fail = |index: usize, _attempt: u32| failed_pattern(index);
        let results =
            drive_to_terminal(&store, &host, &sim, "retry-key", 25, 5, 0, &should_fail).await;
        assert_exact_results(&results, 25, &should_fail, |_| 1);

        // Retrying a done item is refused and does not dispatch.
        let before = sim.lock().unwrap().dispatched.len();
        let error = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "retry-key", "item": "item-0" }),
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("retry only applies to failed items"),
            "{error}"
        );
        assert_eq!(sim.lock().unwrap().dispatched.len(), before);

        // Retry a single failed item.
        let one = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "retry-key", "item": "item-3" }),
        )
        .await
        .unwrap();
        assert_eq!(one["retried"], 1);
        assert_eq!(one["counts"]["running"], 1);
        assert_eq!(one["counts"]["failed"], 3);
        settle_all_running(&sim, &|_, _| false);

        // Retry the rest.
        let rest = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "retry-key" }),
        )
        .await
        .unwrap();
        assert_eq!(rest["retried"], 3);
        settle_all_running(&sim, &|_, _| false);
        let final_results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "retry-key" }),
        )
        .await
        .unwrap();
        assert_eq!(final_results["status"], "completed");
        assert_exact_results(&final_results, 25, &|_, _| false, |index| {
            if failed_pattern(index) {
                2
            } else {
                1
            }
        });
        assert_eq!(sim.lock().unwrap().dispatched.len(), 29);

        let missing = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "retry-key", "item": "nope" }),
        )
        .await
        .unwrap_err();
        assert!(missing.contains("was not found"), "{missing}");
    }

    #[tokio::test]
    async fn retry_redispatches_the_same_per_item_model() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let submitted = call(
            &store,
            &host,
            &sim,
            json!({
                "op": "submit",
                "key": "model-retry",
                "concurrency": 2,
                "items": [
                    { "id": "item-0", "task": "a", "kind": "edit", "provider": "openai", "model": "gpt-5.6-sol" },
                    { "id": "item-1", "task": "b", "kind": "research", "provider": "anthropic", "model": "claude-sonnet-4.5" },
                ],
            }),
        )
        .await
        .unwrap();
        assert_eq!(submitted["items"][0]["provider"], "openai");
        assert_eq!(submitted["items"][0]["model"], "gpt-5.6-sol");
        {
            let mut state = sim.lock().unwrap();
            state.settle("item-0", false, "", Some("boom"), Vec::new());
            state.settle("item-1", true, "ok", None, Vec::new());
        }
        let retried = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "model-retry", "item": "item-0" }),
        )
        .await
        .unwrap();
        assert_eq!(retried["retried"], 1);
        let dispatched = sim.lock().unwrap().dispatched.clone();
        let item_0: Vec<&SwarmItemSpec> = dispatched
            .iter()
            .filter(|(id, _)| id == "item-0")
            .map(|(_, spec)| spec)
            .collect();
        assert_eq!(item_0.len(), 2, "one dispatch plus one retry");
        for spec in item_0 {
            assert_eq!(spec.provider.as_deref(), Some("openai"));
            assert_eq!(spec.model.as_deref(), Some("gpt-5.6-sol"));
        }
        // The retried worker is still pinned on the durable item.
        let results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "model-retry" }),
        )
        .await
        .unwrap();
        assert_eq!(results["items"][0]["provider"], "openai");
        assert_eq!(results["items"][0]["model"], "gpt-5.6-sol");
    }

    #[tokio::test]
    async fn cancel_batch_and_item_stop_dispatch_and_signal_workers() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let submitted = call(&store, &host, &sim, submit_args("cancel-key", 25, 5, 0))
            .await
            .unwrap();
        assert_eq!(submitted["counts"]["running"], 5);
        assert_eq!(submitted["counts"]["queued"], 20);

        // Settle two workers so the batch has real done items to preserve.
        for index in [0usize, 1] {
            sim.lock().unwrap().settle(
                &format!("item-{index}"),
                true,
                &format!("worker {index} done"),
                None,
                vec![format!("src/item-{index}.rs")],
            );
        }
        let cancelled = call(
            &store,
            &host,
            &sim,
            json!({ "op": "cancel", "key": "cancel-key" }),
        )
        .await
        .unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["cancelled"], true);
        assert_eq!(cancelled["cancelled_items"], 23);
        assert_eq!(cancelled["counts"]["done"], 2);
        assert_eq!(cancelled["counts"]["cancelled"], 23);
        assert_eq!(cancelled["counts"]["running"], 0);
        assert_eq!(cancelled["counts"]["queued"], 0);
        let cancelled_subs = sim.lock().unwrap().cancelled.len();
        assert_eq!(
            cancelled_subs, 3,
            "the 3 still-running workers were signalled"
        );
        let dispatched_before = sim.lock().unwrap().dispatched.len();
        assert_eq!(dispatched_before, 5);

        // Polling a cancelled batch never dispatches more work.
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "cancel-key" }),
        )
        .await
        .unwrap();
        assert_eq!(status["status"], "cancelled");
        assert_eq!(sim.lock().unwrap().dispatched.len(), dispatched_before);

        let retry_error = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "cancel-key" }),
        )
        .await
        .unwrap_err();
        assert!(retry_error.contains("cancelled"), "{retry_error}");

        // Item-level cancel: cancel one queued item, let the rest finish.
        let item_batch = call(&store, &host, &sim, submit_args("item-cancel", 5, 2, 0))
            .await
            .unwrap();
        assert_eq!(item_batch["counts"]["running"], 2);
        let item_cancelled = call(
            &store,
            &host,
            &sim,
            json!({ "op": "cancel", "key": "item-cancel", "item": "item-4" }),
        )
        .await
        .unwrap();
        assert_eq!(item_cancelled["cancelled_items"], 1);
        assert_eq!(item_cancelled["status"], "running");
        assert_eq!(item_cancelled["counts"]["cancelled"], 1);
        assert_eq!(item_cancelled["counts"]["queued"], 2);
        // Cancelling the same item again is an idempotent no-op.
        let again = call(
            &store,
            &host,
            &sim,
            json!({ "op": "cancel", "key": "item-cancel", "item": "item-4" }),
        )
        .await
        .unwrap();
        assert_eq!(again["cancelled_items"], 0);

        let mut guard = 0;
        loop {
            guard += 1;
            assert!(guard <= 10, "item-cancel batch did not converge");
            settle_all_running(&sim, &|_, _| false);
            let status = call(
                &store,
                &host,
                &sim,
                json!({ "op": "status", "key": "item-cancel" }),
            )
            .await
            .unwrap();
            if status["counts"]["running"] == 0 && status["counts"]["queued"] == 0 {
                assert_eq!(status["status"], "partial");
                assert_eq!(status["counts"]["done"], 4);
                assert_eq!(status["counts"]["cancelled"], 1);
                break;
            }
        }
    }

    #[tokio::test]
    async fn cancelling_a_running_item_signals_it_and_refills_the_slot() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        call(&store, &host, &sim, submit_args("cancel-refill", 5, 2, 0))
            .await
            .unwrap();
        let running_sub = {
            let state = sim.lock().unwrap();
            state
                .active
                .iter()
                .find(|(_, id)| id.as_str() == "item-0")
                .map(|(sub, _)| sub.clone())
                .expect("item-0 is running")
        };
        let cancelled = call(
            &store,
            &host,
            &sim,
            json!({ "op": "cancel", "key": "cancel-refill", "item": "item-0" }),
        )
        .await
        .unwrap();
        assert_eq!(cancelled["cancelled_items"], 1);
        assert_eq!(cancelled["counts"]["cancelled"], 1);
        // The freed slot is refilled in the same call: item-2 starts, so
        // running is back at the bound and two items remain queued.
        assert_eq!(cancelled["counts"]["running"], 2);
        assert_eq!(cancelled["counts"]["queued"], 2);
        assert_eq!(cancelled["counts"]["total"], 5);
        let state = sim.lock().unwrap();
        assert_eq!(state.cancelled, vec![running_sub]);
        assert_eq!(state.dispatched.len(), 3);
    }

    #[tokio::test]
    async fn dispatch_start_failure_marks_only_that_item_and_waits_for_explicit_retry() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        sim.lock()
            .unwrap()
            .fail_dispatch_for
            .insert("item-2".to_string());
        let submitted = call(&store, &host, &sim, submit_args("deny-key", 5, 4, 3))
            .await
            .unwrap();
        // item-2 failed to start; the pump kept going and dispatched item-4.
        assert_eq!(submitted["counts"]["failed"], 1);
        assert_eq!(submitted["counts"]["running"], 4);
        assert_eq!(submitted["counts"]["queued"], 0);
        let items = submitted["items"].as_array().unwrap();
        let failed_item = &items[2];
        assert_eq!(failed_item["state"], "failed");
        assert_eq!(failed_item["attempts"], 1);
        assert_eq!(failed_item["task_id"], Value::Null);
        assert_eq!(failed_item["dispatch_id"], Value::Null);

        // Auto-retry (max_retries=3) must NOT re-prompt a dispatch-start failure.
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "deny-key" }),
        )
        .await
        .unwrap();
        assert_eq!(status["counts"]["failed"], 1);
        assert_eq!(status["items"][2]["attempts"], 1);

        settle_all_running(&sim, &|_, _| false);
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "deny-key" }),
        )
        .await
        .unwrap();
        assert_eq!(status["status"], "failed");
        assert_eq!(status["counts"]["done"], 4);
        assert_eq!(status["counts"]["failed"], 1);

        // Explicit retry after the denial clears succeeds.
        sim.lock().unwrap().fail_dispatch_for.clear();
        let retried = call(
            &store,
            &host,
            &sim,
            json!({ "op": "retry", "key": "deny-key", "item": "item-2" }),
        )
        .await
        .unwrap();
        assert_eq!(retried["retried"], 1);
        assert_eq!(retried["counts"]["running"], 1);
        settle_all_running(&sim, &|_, _| false);
        let results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "deny-key" }),
        )
        .await
        .unwrap();
        assert_eq!(results["status"], "completed");
        assert_eq!(results["counts"]["done"], 5);
        assert_eq!(results["items"][2]["attempts"], 2);
        assert_eq!(results["items"][2]["summary"], json!("worker 2 done"));
    }

    #[tokio::test]
    async fn restart_reconciliation_uses_the_board_and_never_fabricates_outcomes() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        let submitted = call(&store, &host, &sim, submit_args("restart-key", 5, 5, 0))
            .await
            .unwrap();
        assert_eq!(submitted["counts"]["running"], 5);

        // supervision::reconcile_stale marks interrupted dispatches failed with
        // this error on app restart. Simulate that for 3 workers.
        {
            let mut state = sim.lock().unwrap();
            let running = state.running_item_ids();
            for (position, item_id) in running.iter().enumerate() {
                if position < 3 {
                    state.settle(
                        item_id,
                        false,
                        "",
                        Some("interrupted by app restart"),
                        Vec::new(),
                    );
                }
            }
        }
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "restart-key" }),
        )
        .await
        .unwrap();
        assert_eq!(status["counts"]["failed"], 3);
        assert_eq!(status["counts"]["running"], 2);
        let results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "restart-key" }),
        )
        .await
        .unwrap();
        assert_eq!(
            results["items"][0]["error"],
            json!("interrupted by app restart")
        );
        assert_eq!(results["items"][0]["state"], "failed");

        // Remove one running task from the board window: the item stays running
        // rather than being reported as done or failed.
        {
            let mut state = sim.lock().unwrap();
            let remaining = state.running_item_ids();
            let missing_item = remaining.last().unwrap().clone();
            let sub = state
                .active
                .iter()
                .find(|(_, id)| id.as_str() == missing_item.as_str())
                .map(|(sub, _)| sub.clone())
                .unwrap();
            let task_id = state
                .board
                .iter()
                .find_map(|(task_id, entry)| {
                    entry
                        .dispatches
                        .iter()
                        .any(|dispatch| dispatch.sub_agent_id == sub)
                        .then(|| task_id.clone())
                })
                .unwrap();
            state.board.remove(&task_id);
            state.active.remove(&sub);
        }
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "restart-key" }),
        )
        .await
        .unwrap();
        assert_eq!(status["counts"]["failed"], 3);
        assert_eq!(status["counts"]["running"], 2);
        let missing_index = (0..5)
            .find(|index| status["items"][*index]["id"] == "item-4")
            .unwrap();
        assert_eq!(status["items"][missing_index]["state"], "running");

        // Settle the one visible worker; the invisible one stays running.
        settle_all_running(&sim, &|_, _| false);
        let results = call(
            &store,
            &host,
            &sim,
            json!({ "op": "results", "key": "restart-key" }),
        )
        .await
        .unwrap();
        assert_eq!(results["counts"]["done"], 1);
        assert_eq!(results["counts"]["failed"], 3);
        assert_eq!(results["counts"]["running"], 1);
        assert_eq!(results["status"], "running");
        assert_eq!(results["items"][missing_index]["state"], "running");
        assert_eq!(results["items"][missing_index]["summary"], Value::Null);
        assert_eq!(results["items"][missing_index]["error"], Value::Null);

        // An attempt marker with no task id (crash between persist and spawn)
        // is reported as an interrupted dispatch, not re-run silently.
        let mut broken = SwarmBatch {
            id: "swarm-broken".into(),
            key: "broken".into(),
            project_dir: PROJECT.into(),
            thread_id: THREAD.into(),
            spec_hash: "x".into(),
            concurrency: 2,
            max_retries: 0,
            cancelled: false,
            created_at_ms: 1,
            updated_at_ms: 1,
            items: vec![SwarmItem {
                index: 0,
                id: "#1".into(),
                title: String::new(),
                task: "t".into(),
                context: String::new(),
                kind: "edit".into(),
                provider: None,
                model: None,
                state: ItemState::Running,
                attempts: 1,
                task_id: None,
                dispatch_id: None,
                sub_agent_id: None,
                summary: None,
                error: None,
                changed_files: Vec::new(),
                updated_at_ms: 1,
            }],
        };
        store.insert_batch(&broken).unwrap();
        reconcile_batch(&store, &host, &mut broken).await.unwrap();
        assert_eq!(broken.items[0].state, ItemState::Failed);
        assert!(broken.items[0]
            .error
            .as_deref()
            .unwrap()
            .contains("interrupted before the supervised task was created"));
        assert_eq!(broken.items[0].attempts, 1);
    }

    #[tokio::test]
    async fn list_reports_counts_and_missing_keys_are_errors() {
        let store = MemorySwarmStore::default();
        let sim = Arc::new(Mutex::new(SimState::default()));
        let host = FakeHost {
            state: Arc::clone(&sim),
        };
        call(&store, &host, &sim, submit_args("list-a", 5, 2, 0))
            .await
            .unwrap();
        call(&store, &host, &sim, submit_args("list-b", 3, 3, 0))
            .await
            .unwrap();
        let listed = call(&store, &host, &sim, json!({ "op": "list" }))
            .await
            .unwrap();
        let rows = listed["batches"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let mut keys: Vec<&str> = rows
            .iter()
            .map(|row| row["key"].as_str().unwrap())
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["list-a", "list-b"]);
        for row in rows {
            assert_eq!(
                row["counts"]["total"],
                row["counts"]["queued"].as_u64().unwrap()
                    + row["counts"]["running"].as_u64().unwrap()
                    + row["counts"]["done"].as_u64().unwrap()
                    + row["counts"]["failed"].as_u64().unwrap()
                    + row["counts"]["cancelled"].as_u64().unwrap()
            );
        }
        for op in ["status", "results", "retry", "cancel"] {
            let error = call(
                &store,
                &host,
                &sim,
                json!({ "op": op, "key": "missing-key" }),
            )
            .await
            .unwrap_err();
            assert!(error.contains("was not found"), "{op}: {error}");
        }
        // Items are returned in index order even if ids were custom.
        let status = call(
            &store,
            &host,
            &sim,
            json!({ "op": "status", "key": "list-b" }),
        )
        .await
        .unwrap();
        let states = item_states(&status);
        assert_eq!(states, vec!["running"; 3]);
    }
}
