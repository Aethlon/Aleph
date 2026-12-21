//! Privacy-safe behaviour telemetry for the HARU agentic loop and Vanta.
//!
//! This crate owns the *shape* of what HARU records about itself, the SQLite
//! store, and the aggregates the CLI prints. It deliberately has no Tauri, no
//! host, and no agent dependency: the app records, the CLI reads, and both open
//! the same file.
//!
//! # What is recorded
//!
//! Only machine behaviour:
//!
//! * run lifecycle — start/end, outcome, duration, turns, tool calls, tokens;
//! * tool calls — name, status, duration, error class (never arguments/results);
//! * verification — did the programmatic gate pass, and after how many cycles;
//! * model failures — class only (auth, rate limit, timeout, context, parse);
//! * Vanta index passes — files/symbols/edges/revision/duration;
//! * prompt *classification* — length bucket and a correction heuristic, never
//!   the prompt text.
//!
//! # What is never recorded
//!
//! Prompt text, messages, file contents, paths, tool arguments, tool output,
//! secrets, URLs, or anything typed by the user. Project, thread, session and
//! run ids are hashed with an install-local salt before they reach the database,
//! so rows correlate within one install and cannot be joined back to a
//! conversation. Model and provider *names* are recorded so token spend can be
//! attributed; endpoints and credentials are not.
//!
//! The salt lives in the telemetry database (`telemetry_meta.install_salt`) and
//! never leaves the machine. Deleting the telemetry database rotates it.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

pub const SCHEMA_VERSION: i64 = 1;

// -- event vocabulary ---------------------------------------------------------
//
// A closed set on purpose: a new event is a code change and a doc change, not a
// string invented at a call site. `tool.call` is the only high-volume kind.

pub const RUN_START: &str = "run.start";
pub const RUN_END: &str = "run.end";
pub const TOOL_CALL: &str = "tool.call";
pub const VERIFY: &str = "verify";
pub const MODEL_ERROR: &str = "model.error";
pub const VANTA_INDEX: &str = "vanta.index";
/// A person answered the "Did HARU get the work done?" check-in. `status` is
/// `yes` or `no`; nothing else is recorded.
pub const FEEDBACK: &str = "user.feedback";
/// A Rust panic. Location and message are deliberately not stored.
pub const PANIC: &str = "error.panic";

/// Outcomes a run can settle at. `verified` is the only one that means "the
/// workspace compiled after the edits"; `unverified` means edits happened and
/// the gate was skipped or exhausted its cycles.
pub const OUTCOME_DONE: &str = "done";
pub const OUTCOME_VERIFIED: &str = "verified";
pub const OUTCOME_UNVERIFIED: &str = "unverified";
pub const OUTCOME_ERROR: &str = "error";
pub const OUTCOME_CANCELLED: &str = "cancelled";
pub const OUTCOME_INTERRUPTED: &str = "interrupted";

const STATUS_ERROR: &str = "error";

/// One row. Every field except `kind` is optional because kinds share a table:
/// a `tool.call` has a duration and status, a `vanta.index` has counts in
/// `detail`, a `run.end` has everything.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Event {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input_tokens: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output_tokens: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cached_tokens: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub turns: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tool_calls: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    /// Raw ids are hashed on insert; these fields never hold a raw id at rest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Bounded structured facts. Must never contain prose, paths or arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 0 means "now"; the store stamps it.
    #[serde(default)]
    pub ts_ms: i64,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

impl Event {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            ..Self::default()
        }
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn status(mut self, status: impl Into<String>) -> Self {
        self.status = Some(status.into());
        self
    }

    pub fn duration_ms(mut self, ms: i64) -> Self {
        self.duration_ms = Some(ms);
        self
    }

    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }

    pub fn tokens(mut self, input: i64, output: i64, cached: i64) -> Self {
        self.input_tokens = input;
        self.output_tokens = output;
        self.cached_tokens = cached;
        self
    }

    pub fn run_counts(mut self, turns: i64, tool_calls: i64) -> Self {
        self.turns = turns;
        self.tool_calls = tool_calls;
        self
    }

    pub fn error_kind(mut self, kind: impl Into<String>) -> Self {
        self.error_kind = Some(kind.into());
        self
    }

    pub fn project(mut self, project: impl Into<String>) -> Self {
        self.project = Some(project.into());
        self
    }

    pub fn thread(mut self, thread: impl Into<String>) -> Self {
        self.thread = Some(thread.into());
        self
    }

    pub fn session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    pub fn run(mut self, run: impl Into<String>) -> Self {
        self.run = Some(run.into());
        self
    }

    pub fn detail(mut self, detail: serde_json::Value) -> Self {
        self.detail = serde_json::to_string(&detail).ok();
        self
    }
}

// -- store --------------------------------------------------------------------

pub struct Store {
    conn: Connection,
    salt: String,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("telemetry: create {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("telemetry: open: {e}"))?;
        Self::from_connection(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| format!("telemetry: open: {e}"))?;
        Self::from_connection(conn)
    }

    fn from_connection(conn: Connection) -> Result<Self, String> {
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("telemetry: busy timeout: {e}"))?;
        // WAL keeps the CLI readable while the app writes. Failure is not fatal
        // (an in-memory or unusual filesystem rejects it), so it is ignored.
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        conn.execute_batch(SCHEMA)
            .map_err(|e| format!("telemetry: schema: {e}"))?;
        let mut store = Self {
            conn,
            salt: String::new(),
        };
        store.set_meta_if_missing("schema_version", &SCHEMA_VERSION.to_string())?;
        store.set_meta_if_missing("enabled", "1")?;
        let salt = match store.meta("install_salt")? {
            Some(salt) if !salt.is_empty() => salt,
            _ => {
                let salt = generate_salt();
                store.set_meta("install_salt", &salt)?;
                salt
            }
        };
        store.salt = salt;
        Ok(store)
    }

    /// Hash a raw id with the install salt. 16 hex chars is enough to group
    /// rows and useless for recovering the input.
    pub fn hash(&self, raw: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.salt.as_bytes());
        hasher.update(b"\0");
        hasher.update(raw.as_bytes());
        let digest = hasher.finalize();
        let mut out = String::with_capacity(16);
        for byte in &digest[..8] {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT value FROM telemetry_meta WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| format!("telemetry: meta: {e}"))
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO telemetry_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|e| format!("telemetry: meta write: {e}"))
    }

    fn set_meta_if_missing(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO telemetry_meta (key, value) VALUES (?1, ?2)",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|e| format!("telemetry: meta write: {e}"))
    }

    pub fn enabled(&self) -> bool {
        self.meta("enabled")
            .ok()
            .flatten()
            .map(|value| value != "0")
            .unwrap_or(true)
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        self.set_meta("enabled", if enabled { "1" } else { "0" })
    }

    /// Insert one event. A disabled store is a silent no-op rather than an
    /// error: callers record from the hot loop and must never fail a run.
    pub fn record(&self, event: &Event) -> Result<i64, String> {
        if !self.enabled() {
            return Ok(0);
        }
        let ts = if event.ts_ms > 0 {
            event.ts_ms
        } else {
            now_ms()
        };
        let project = event.project.as_deref().map(|raw| self.hash(raw));
        let thread = event.thread.as_deref().map(|raw| self.hash(raw));
        let session = event.session.as_deref().map(|raw| self.hash(raw));
        let run = event.run.as_deref().map(|raw| self.hash(raw));
        self.conn
            .execute(
                "INSERT INTO telemetry_events
                   (ts_ms, kind, name, status, duration_ms, model, provider,
                    input_tokens, output_tokens, cached_tokens, turns, tool_calls,
                    error_kind, project_hash, thread_hash, session_hash, run_hash, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                params![
                    ts,
                    event.kind,
                    event.name,
                    event.status,
                    event.duration_ms,
                    event.model,
                    event.provider,
                    event.input_tokens,
                    event.output_tokens,
                    event.cached_tokens,
                    event.turns,
                    event.tool_calls,
                    event.error_kind,
                    project,
                    thread,
                    session,
                    run,
                    event.detail,
                ],
            )
            .map_err(|e| format!("telemetry: insert: {e}"))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn record_many(&self, events: &[Event]) -> Result<usize, String> {
        let mut written = 0;
        for event in events {
            if self.record(event)? > 0 {
                written += 1;
            }
        }
        Ok(written)
    }

    pub fn clear(&self) -> Result<usize, String> {
        self.conn
            .execute("DELETE FROM telemetry_events", [])
            .map_err(|e| format!("telemetry: clear: {e}"))
    }

    pub fn status(&self) -> Result<StoreStatus, String> {
        let (events, first, last): (i64, Option<i64>, Option<i64>) = self
            .conn
            .query_row(
                "SELECT COUNT(*), MIN(ts_ms), MAX(ts_ms) FROM telemetry_events",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|e| format!("telemetry: status: {e}"))?;
        Ok(StoreStatus {
            enabled: self.enabled(),
            events: events as u64,
            first_ms: first,
            last_ms: last,
            schema_version: SCHEMA_VERSION,
        })
    }

    // -- aggregates ----------------------------------------------------------

    pub fn summary(&self, since_ms: i64, project: Option<&str>) -> Result<Summary, String> {
        let starts = self.run_starts(since_ms, project)?;
        let ends = self.run_ends(since_ms, project)?;
        let mut rows = join_runs(starts, ends);
        mark_corrections(&mut rows);

        let mut summary = Summary {
            since_ms,
            ..Summary::default()
        };
        for row in &rows {
            summary.runs += 1;
            summary.turns += row.turns as u64;
            summary.tool_calls_from_runs += row.tool_calls as u64;
            summary.input_tokens += row.input_tokens as u64;
            summary.output_tokens += row.output_tokens as u64;
            summary.cached_tokens += row.cached_tokens as u64;
            summary.total_duration_ms += row.duration_ms.max(0) as u64;
            match row.outcome.as_str() {
                OUTCOME_VERIFIED => {
                    summary.completed += 1;
                    summary.verified += 1;
                }
                OUTCOME_DONE => summary.completed += 1,
                OUTCOME_UNVERIFIED => {
                    summary.completed += 1;
                    summary.unverified += 1;
                }
                OUTCOME_CANCELLED => summary.cancelled += 1,
                OUTCOME_ERROR | OUTCOME_INTERRUPTED => summary.failed += 1,
                _ => {}
            }
            if row.corrected {
                summary.corrected += 1;
            }
            if row.has_next {
                summary.threads_with_followup += 1;
            }
        }
        if summary.runs > 0 {
            summary.completion_rate = summary.completed as f64 / summary.runs as f64;
            summary.verification_rate = summary.verified as f64 / summary.runs as f64;
            summary.avg_turns = summary.turns as f64 / summary.runs as f64;
            summary.avg_duration_ms = summary.total_duration_ms as f64 / summary.runs as f64;
            summary.tokens_per_run =
                (summary.input_tokens + summary.output_tokens) as f64 / summary.runs as f64;
        }
        if summary.verified > 0 {
            summary.tokens_per_verified =
                (summary.input_tokens + summary.output_tokens) as f64 / summary.verified as f64;
        }
        if summary.threads_with_followup > 0 {
            summary.correction_rate =
                summary.corrected as f64 / summary.threads_with_followup as f64;
        }

        let tool_stats = self.tool_stats(since_ms, project)?;
        summary.tool_calls = tool_stats.iter().map(|t| t.calls).sum();
        summary.tool_failures = tool_stats.iter().map(|t| t.failures).sum();
        if summary.tool_calls > 0 {
            summary.tool_failure_rate = summary.tool_failures as f64 / summary.tool_calls as f64;
        }
        summary.top_tools = tool_stats.iter().take(6).cloned().collect();

        let errors = self.error_groups(since_ms, project)?;
        summary.top_errors = errors.into_iter().take(6).collect();
        summary.vanta_indexes = self.count_kind(VANTA_INDEX, since_ms, project)?;
        let (yes, no) = self.feedback_counts(since_ms, project)?;
        summary.feedback_yes = yes;
        summary.feedback_no = no;
        if yes + no > 0 {
            summary.satisfaction_rate = yes as f64 / (yes + no) as f64;
        }
        Ok(summary)
    }

    pub fn runs(
        &self,
        since_ms: i64,
        project: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunRow>, String> {
        let starts = self.run_starts(since_ms, project)?;
        let ends = self.run_ends(since_ms, project)?;
        let mut rows = join_runs(starts, ends);
        mark_corrections(&mut rows);
        rows.reverse();
        rows.truncate(limit.clamp(1, 5_000));
        Ok(rows)
    }

    fn run_starts(&self, since_ms: i64, project: Option<&str>) -> Result<Vec<StartRow>, String> {
        let project_hash = project.map(|p| self.hash(p));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ts_ms, run_hash, thread_hash, model, provider, detail
                   FROM telemetry_events
                  WHERE kind = ?1 AND ts_ms >= ?2
                    AND (?3 IS NULL OR project_hash = ?3)
                  ORDER BY ts_ms ASC, id ASC",
            )
            .map_err(|e| format!("telemetry: runs: {e}"))?;
        let rows = stmt
            .query_map(params![RUN_START, since_ms, project_hash], |row| {
                Ok(StartRow {
                    ts_ms: row.get(0)?,
                    run_hash: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    thread_hash: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    model: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    provider: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    detail: row.get::<_, Option<String>>(5)?,
                })
            })
            .map_err(|e| format!("telemetry: runs: {e}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| format!("telemetry: runs: {e}"))
    }

    fn run_ends(&self, since_ms: i64, project: Option<&str>) -> Result<Vec<EndRow>, String> {
        let project_hash = project.map(|p| self.hash(p));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ts_ms, run_hash, status, duration_ms, turns, tool_calls,
                        input_tokens, output_tokens, cached_tokens, detail
                   FROM telemetry_events
                  WHERE kind = ?1 AND ts_ms >= ?2
                    AND (?3 IS NULL OR project_hash = ?3)
                  ORDER BY ts_ms ASC, id ASC",
            )
            .map_err(|e| format!("telemetry: runs: {e}"))?;
        let rows = stmt
            .query_map(params![RUN_END, since_ms, project_hash], |row| {
                Ok(EndRow {
                    ts_ms: row.get(0)?,
                    run_hash: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    outcome: row
                        .get::<_, Option<String>>(2)?
                        .unwrap_or_else(|| OUTCOME_INTERRUPTED.to_string()),
                    duration_ms: row.get(3)?,
                    turns: row.get(4)?,
                    tool_calls: row.get(5)?,
                    input_tokens: row.get(6)?,
                    output_tokens: row.get(7)?,
                    cached_tokens: row.get(8)?,
                    detail: row.get::<_, Option<String>>(9)?,
                })
            })
            .map_err(|e| format!("telemetry: runs: {e}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| format!("telemetry: runs: {e}"))
    }

    pub fn tool_stats(
        &self,
        since_ms: i64,
        project: Option<&str>,
    ) -> Result<Vec<ToolStat>, String> {
        let project_hash = project.map(|p| self.hash(p));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT COALESCE(name, 'unknown'), status, duration_ms, error_kind
                   FROM telemetry_events
                  WHERE kind = ?1 AND ts_ms >= ?2
                    AND (?3 IS NULL OR project_hash = ?3)",
            )
            .map_err(|e| format!("telemetry: tools: {e}"))?;
        let rows = stmt
            .query_map(params![TOOL_CALL, since_ms, project_hash], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|e| format!("telemetry: tools: {e}"))?;

        struct Acc {
            calls: u64,
            failures: u64,
            durations: Vec<i64>,
            errors: HashMap<String, u64>,
        }
        let mut by_tool: HashMap<String, Acc> = HashMap::new();
        for row in rows {
            let (name, status, duration, error_kind) =
                row.map_err(|e| format!("telemetry: tools: {e}"))?;
            let acc = by_tool.entry(name).or_insert_with(|| Acc {
                calls: 0,
                failures: 0,
                durations: Vec::new(),
                errors: HashMap::new(),
            });
            acc.calls += 1;
            if status.as_deref() == Some(STATUS_ERROR) {
                acc.failures += 1;
                let kind = error_kind.unwrap_or_else(|| "tool_error".to_string());
                *acc.errors.entry(kind).or_insert(0) += 1;
            }
            if let Some(ms) = duration {
                acc.durations.push(ms);
            }
        }

        let mut stats: Vec<ToolStat> = by_tool
            .into_iter()
            .map(|(name, mut acc)| {
                acc.durations.sort_unstable();
                let top_error = acc
                    .errors
                    .into_iter()
                    .max_by_key(|(_, count)| *count)
                    .map(|(kind, _)| kind);
                ToolStat {
                    name,
                    calls: acc.calls,
                    failures: acc.failures,
                    failure_rate: if acc.calls == 0 {
                        0.0
                    } else {
                        acc.failures as f64 / acc.calls as f64
                    },
                    p50_ms: percentile(&acc.durations, 0.50),
                    p95_ms: percentile(&acc.durations, 0.95),
                    top_error,
                }
            })
            .collect();
        stats.sort_by(|a, b| b.calls.cmp(&a.calls).then_with(|| a.name.cmp(&b.name)));
        Ok(stats)
    }

    pub fn error_groups(
        &self,
        since_ms: i64,
        project: Option<&str>,
    ) -> Result<Vec<ErrorGroup>, String> {
        let project_hash = project.map(|p| self.hash(p));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT COALESCE(error_kind, 'unknown'), COALESCE(name, kind),
                        COUNT(*), MAX(ts_ms)
                   FROM telemetry_events
                  WHERE kind IN (?1, ?2, ?3, ?4) AND ts_ms >= ?5
                    AND (?6 IS NULL OR project_hash = ?6)
                    AND (status = 'error' OR kind = ?1)
                  GROUP BY error_kind, name
                  ORDER BY COUNT(*) DESC, MAX(ts_ms) DESC",
            )
            .map_err(|e| format!("telemetry: errors: {e}"))?;
        let rows = stmt
            .query_map(
                params![
                    MODEL_ERROR,
                    TOOL_CALL,
                    VERIFY,
                    PANIC,
                    since_ms,
                    project_hash
                ],
                |row| {
                    Ok(ErrorGroup {
                        kind: row.get(0)?,
                        source: row.get(1)?,
                        count: row.get::<_, i64>(2)? as u64,
                        last_ms: row.get(3)?,
                    })
                },
            )
            .map_err(|e| format!("telemetry: errors: {e}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| format!("telemetry: errors: {e}"))
    }

    pub fn daily_tokens(
        &self,
        since_ms: i64,
        project: Option<&str>,
    ) -> Result<Vec<TokenDay>, String> {
        let project_hash = project.map(|p| self.hash(p));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ts_ms, status, input_tokens, output_tokens, cached_tokens
                   FROM telemetry_events
                  WHERE kind = ?1 AND ts_ms >= ?2
                    AND (?3 IS NULL OR project_hash = ?3)
                  ORDER BY ts_ms ASC",
            )
            .map_err(|e| format!("telemetry: tokens: {e}"))?;
        let rows = stmt
            .query_map(params![RUN_END, since_ms, project_hash], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| format!("telemetry: tokens: {e}"))?;

        let mut days: HashMap<String, TokenDay> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for row in rows {
            let (ts, outcome, input, output, cached) =
                row.map_err(|e| format!("telemetry: tokens: {e}"))?;
            let key = day_key(ts);
            if !days.contains_key(&key) {
                order.push(key.clone());
            }
            let day = days.entry(key.clone()).or_insert_with(|| TokenDay {
                day: key,
                ..TokenDay::default()
            });
            day.runs += 1;
            if outcome == OUTCOME_VERIFIED {
                day.verified += 1;
            }
            day.input_tokens += input.max(0) as u64;
            day.output_tokens += output.max(0) as u64;
            day.cached_tokens += cached.max(0) as u64;
        }
        let mut out: Vec<TokenDay> = order
            .into_iter()
            .filter_map(|key| days.remove(&key))
            .collect();
        out.sort_by(|a, b| a.day.cmp(&b.day));
        Ok(out)
    }

    pub fn recent(&self, limit: usize, kind: Option<&str>) -> Result<Vec<RecentEvent>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ts_ms, kind, name, status, duration_ms, model, provider,
                        input_tokens, output_tokens, cached_tokens, turns, tool_calls,
                        error_kind, project_hash, thread_hash, run_hash, detail
                   FROM telemetry_events
                  WHERE (?1 IS NULL OR kind = ?1)
                  ORDER BY ts_ms DESC, id DESC
                  LIMIT ?2",
            )
            .map_err(|e| format!("telemetry: recent: {e}"))?;
        let rows = stmt
            .query_map(params![kind, limit.clamp(1, 2_000) as i64], |row| {
                Ok(RecentEvent {
                    ts_ms: row.get(0)?,
                    kind: row.get(1)?,
                    name: row.get(2)?,
                    status: row.get(3)?,
                    duration_ms: row.get(4)?,
                    model: row.get(5)?,
                    provider: row.get(6)?,
                    input_tokens: row.get(7)?,
                    output_tokens: row.get(8)?,
                    cached_tokens: row.get(9)?,
                    turns: row.get(10)?,
                    tool_calls: row.get(11)?,
                    error_kind: row.get(12)?,
                    project_hash: row.get(13)?,
                    thread_hash: row.get(14)?,
                    run_hash: row.get(15)?,
                    detail: row.get(16)?,
                })
            })
            .map_err(|e| format!("telemetry: recent: {e}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| format!("telemetry: recent: {e}"))
    }

    fn count_kind(&self, kind: &str, since_ms: i64, project: Option<&str>) -> Result<u64, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM telemetry_events
                  WHERE kind = ?1 AND ts_ms >= ?2
                    AND (?3 IS NULL OR project_hash = ?3)",
                params![kind, since_ms, project.map(|p| self.hash(p))],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count as u64)
            .map_err(|e| format!("telemetry: count: {e}"))
    }

    fn feedback_counts(&self, since_ms: i64, project: Option<&str>) -> Result<(u64, u64), String> {
        let project_hash = project.map(|p| self.hash(p));
        self.conn
            .query_row(
                "SELECT
                   COALESCE(SUM(CASE WHEN status = 'yes' THEN 1 ELSE 0 END), 0),
                   COALESCE(SUM(CASE WHEN status = 'no' THEN 1 ELSE 0 END), 0)
                 FROM telemetry_events
                 WHERE kind = ?1 AND ts_ms >= ?2
                   AND (?3 IS NULL OR project_hash = ?3)",
                params![FEEDBACK, since_ms, project_hash],
                |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64)),
            )
            .map_err(|e| format!("telemetry: feedback: {e}"))
    }

    /// One JSON document holding everything the CLI can print. Export is a read,
    /// not a copy of the database: hashes and bounded details only.
    pub fn export(
        &self,
        since_ms: i64,
        project: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let summary = self.summary(since_ms, project)?;
        let runs = self.runs(since_ms, project, 500)?;
        let tools = self.tool_stats(since_ms, project)?;
        let errors = self.error_groups(since_ms, project)?;
        let daily = self.daily_tokens(since_ms, project)?;
        Ok(serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "generated_ms": now_ms(),
            "since_ms": since_ms,
            "privacy": {
                "raw_text": false,
                "tool_arguments": false,
                "tool_output": false,
                "file_paths": false,
                "ids": "sha256(salt + id), first 8 bytes",
            },
            "summary": summary,
            "runs": runs,
            "tools": tools,
            "errors": errors,
            "daily": daily,
        }))
    }
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS telemetry_events (
    id            INTEGER PRIMARY KEY,
    ts_ms         INTEGER NOT NULL,
    kind          TEXT NOT NULL,
    name          TEXT,
    status        TEXT,
    duration_ms   INTEGER,
    model         TEXT,
    provider      TEXT,
    input_tokens  INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cached_tokens INTEGER NOT NULL DEFAULT 0,
    turns         INTEGER NOT NULL DEFAULT 0,
    tool_calls    INTEGER NOT NULL DEFAULT 0,
    error_kind    TEXT,
    project_hash  TEXT,
    thread_hash   TEXT,
    session_hash  TEXT,
    run_hash      TEXT,
    detail        TEXT
);
CREATE INDEX IF NOT EXISTS idx_telemetry_ts ON telemetry_events(ts_ms DESC);
CREATE INDEX IF NOT EXISTS idx_telemetry_kind_ts ON telemetry_events(kind, ts_ms DESC);
CREATE INDEX IF NOT EXISTS idx_telemetry_run ON telemetry_events(run_hash);
CREATE INDEX IF NOT EXISTS idx_telemetry_project ON telemetry_events(project_hash, ts_ms DESC);
CREATE TABLE IF NOT EXISTS telemetry_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

fn generate_salt() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let probe = 0u8;
    let address = &probe as *const u8 as usize;
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(pid.to_le_bytes());
    hasher.update(address.to_le_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(32);
    for byte in &digest[..16] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn percentile(sorted: &[i64], q: f64) -> i64 {
    if sorted.is_empty() {
        return 0;
    }
    let index = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

// -- run join / correction heuristic -----------------------------------------

#[derive(Debug, Clone)]
struct StartRow {
    ts_ms: i64,
    run_hash: String,
    thread_hash: String,
    model: String,
    provider: String,
    detail: Option<String>,
}

#[derive(Debug, Clone)]
struct EndRow {
    ts_ms: i64,
    run_hash: String,
    outcome: String,
    duration_ms: Option<i64>,
    turns: i64,
    tool_calls: i64,
    input_tokens: i64,
    output_tokens: i64,
    cached_tokens: i64,
    detail: Option<String>,
}

fn join_runs(starts: Vec<StartRow>, ends: Vec<EndRow>) -> Vec<RunRow> {
    let mut end_by_run: HashMap<String, EndRow> = HashMap::new();
    for end in ends {
        end_by_run.insert(end.run_hash.clone(), end);
    }
    starts
        .into_iter()
        .map(|start| {
            let detail = start
                .detail
                .as_deref()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                .unwrap_or(serde_json::Value::Null);
            let corrective = detail
                .get("corrective")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let intent = detail
                .get("intent")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mode = detail
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            match end_by_run.remove(&start.run_hash) {
                Some(end) => RunRow {
                    ts_ms: start.ts_ms,
                    ended_ms: end.ts_ms,
                    run_hash: start.run_hash,
                    thread_hash: start.thread_hash,
                    outcome: end.outcome,
                    intent,
                    mode,
                    model: start.model,
                    provider: start.provider,
                    duration_ms: end.duration_ms.unwrap_or(0),
                    turns: end.turns,
                    tool_calls: end.tool_calls,
                    input_tokens: end.input_tokens,
                    output_tokens: end.output_tokens,
                    cached_tokens: end.cached_tokens,
                    corrective,
                    corrected: false,
                    has_next: false,
                    detail: end.detail,
                },
                None => RunRow {
                    ts_ms: start.ts_ms,
                    ended_ms: 0,
                    run_hash: start.run_hash,
                    thread_hash: start.thread_hash,
                    outcome: OUTCOME_INTERRUPTED.to_string(),
                    intent,
                    mode,
                    model: start.model,
                    provider: start.provider,
                    duration_ms: 0,
                    turns: 0,
                    tool_calls: 0,
                    input_tokens: 0,
                    output_tokens: 0,
                    cached_tokens: 0,
                    corrective,
                    corrected: false,
                    has_next: false,
                    detail: None,
                },
            }
        })
        .collect()
}

/// A run is "corrected" when the *next* prompt in the same thread carries the
/// correction signal. This is a heuristic and every surface that prints it says
/// so; it is computed from classification flags, never from prompt text.
fn mark_corrections(rows: &mut [RunRow]) {
    let mut next_by_thread: HashMap<String, usize> = HashMap::new();
    for index in (0..rows.len()).rev() {
        let thread = rows[index].thread_hash.clone();
        if let Some(next) = next_by_thread.get(&thread).copied() {
            rows[index].has_next = true;
            rows[index].corrected = rows[next].corrective;
        }
        next_by_thread.insert(thread, index);
    }
}

// -- public result types ------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoreStatus {
    pub enabled: bool,
    pub events: u64,
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    pub schema_version: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Summary {
    pub since_ms: i64,
    pub runs: u64,
    pub completed: u64,
    pub verified: u64,
    pub unverified: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub corrected: u64,
    pub threads_with_followup: u64,
    pub tool_calls: u64,
    pub tool_failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub turns: u64,
    pub total_duration_ms: u64,
    pub completion_rate: f64,
    pub verification_rate: f64,
    pub correction_rate: f64,
    pub tool_failure_rate: f64,
    pub tokens_per_run: f64,
    pub tokens_per_verified: f64,
    pub avg_turns: f64,
    pub avg_duration_ms: f64,
    pub vanta_indexes: u64,
    pub feedback_yes: u64,
    pub feedback_no: u64,
    pub satisfaction_rate: f64,
    pub top_tools: Vec<ToolStat>,
    pub top_errors: Vec<ErrorGroup>,
    /// Kept out of JSON: this is the sum of per-run tool counts, which can
    /// differ from `tool_calls` (recorded calls) when a run is interrupted.
    #[serde(skip)]
    pub tool_calls_from_runs: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunRow {
    pub ts_ms: i64,
    pub ended_ms: i64,
    pub run_hash: String,
    pub thread_hash: String,
    pub outcome: String,
    pub intent: String,
    pub mode: String,
    pub model: String,
    pub provider: String,
    pub duration_ms: i64,
    pub turns: i64,
    pub tool_calls: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    /// The prompt that started this run looked corrective *and* continued a thread.
    pub corrective: bool,
    /// The next run in this thread looked corrective.
    pub corrected: bool,
    pub has_next: bool,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolStat {
    pub name: String,
    pub calls: u64,
    pub failures: u64,
    pub failure_rate: f64,
    pub p50_ms: i64,
    pub p95_ms: i64,
    pub top_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ErrorGroup {
    pub kind: String,
    pub source: String,
    pub count: u64,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenDay {
    pub day: String,
    pub runs: u64,
    pub verified: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecentEvent {
    pub ts_ms: i64,
    pub kind: String,
    pub name: Option<String>,
    pub status: Option<String>,
    pub duration_ms: Option<i64>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub turns: i64,
    pub tool_calls: i64,
    pub error_kind: Option<String>,
    pub project_hash: Option<String>,
    pub thread_hash: Option<String>,
    pub run_hash: Option<String>,
    pub detail: Option<String>,
}

// -- prompt classification ----------------------------------------------------

/// Classification of the prompt that started a run. No text is retained.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PromptSignal {
    pub corrective: bool,
    pub signals: u32,
    /// `s` < 160 chars, `m` < 800, `l` beyond. Never the text.
    pub bucket: &'static str,
}

/// Correction heuristic. Continuation-only, weighted, and labelled as a
/// heuristic everywhere it surfaces. Two points are required so a bare "no"
/// in a long request does not mark a run as corrected.
pub fn classify_prompt(prompt: &str, continuation: bool) -> PromptSignal {
    let lower = prompt.to_ascii_lowercase();
    let strong = [
        "still broken",
        "still not",
        "still failing",
        "still fails",
        "doesn't work",
        "does not work",
        "didn't work",
        "did not work",
        "not what",
        "that's wrong",
        "thats wrong",
        "incorrect",
        "regression",
        "revert",
        "undo that",
        "you broke",
        "failed again",
        "same error",
    ];
    let weak = [
        " wrong",
        "no, ",
        "nope",
        " again",
        "failed",
        "failing",
        "broken",
        "stuck",
        "not fixed",
        "try again",
    ];
    let mut score = 0u32;
    for phrase in strong {
        if lower.contains(phrase) {
            score += 2;
        }
    }
    for phrase in weak {
        if lower.contains(phrase) {
            score += 1;
        }
    }
    PromptSignal {
        corrective: continuation && score >= 2,
        signals: score,
        bucket: if prompt.chars().count() < 160 {
            "s"
        } else if prompt.chars().count() < 800 {
            "m"
        } else {
            "l"
        },
    }
}

/// Error class from tool output. Only the shape is read; the message is never
/// stored. `None` means the call succeeded.
pub fn classify_tool_output(output: &str) -> Option<&'static str> {
    if !output.starts_with("Tool error:") {
        return None;
    }
    let lower = output.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        Some("timeout")
    } else if lower.contains("permission") || lower.contains("denied") || lower.contains("approval")
    {
        Some("denied")
    } else if lower.contains("not found") || lower.contains("no such file") {
        Some("not_found")
    } else if lower.contains("outside")
        || lower.contains("sandbox")
        || lower.contains("not allowed")
    {
        Some("sandbox")
    } else if lower.contains("cancelled") {
        Some("cancelled")
    } else if lower.contains("exit code") || lower.contains("compile") || lower.contains("error[") {
        Some("build")
    } else {
        Some("tool_error")
    }
}

/// Error class from a provider error string. `401`/`429`/`context`/`timeout`
/// are the classes that change what the harness should do next.
pub fn classify_model_error(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    if lower.contains("401")
        || lower.contains("403")
        || lower.contains("unauthorized")
        || lower.contains("invalid api key")
    {
        "auth"
    } else if lower.contains("429") || lower.contains("rate limit") {
        "rate_limit"
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "timeout"
    } else if lower.contains("context")
        && (lower.contains("length") || lower.contains("window") || lower.contains("overflow"))
    {
        "context"
    } else if lower.contains(" 500")
        || lower.contains(" 502")
        || lower.contains(" 503")
        || lower.contains(" 504")
    {
        "provider_5xx"
    } else if lower.contains("json") || lower.contains("parse") {
        "parse"
    } else if lower.contains("connect") || lower.contains("network") || lower.contains("dns") {
        "network"
    } else {
        "model_error"
    }
}

// -- dates --------------------------------------------------------------------

/// `YYYY-MM-DD` (UTC) without a date crate.
pub fn day_key(ts_ms: i64) -> String {
    let days = ts_ms.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days`, valid for the ranges telemetry lives in.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn format_ms(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return "-".to_string();
    }
    let days = ts_ms.div_euclid(86_400_000);
    let rem = ts_ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let hours = rem / 3_600_000;
    let minutes = (rem % 3_600_000) / 60_000;
    format!("{year:04}-{month:02}-{day:02} {hours:02}:{minutes:02}")
}

pub fn days_ago_ms(days: u32) -> i64 {
    now_ms() - (days as i64) * 86_400_000
}

pub const APP_ID: &str = "com.aethlon.haru";

/// Where the desktop app writes the telemetry database. `haru-telemetry` and
/// the `haru` CLI must resolve the same file, so this lives in the library.
pub fn default_db_path() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("HARU_TELEMETRY_DB") {
        if !path.trim().is_empty() {
            return std::path::PathBuf::from(path);
        }
    }
    if cfg!(windows) {
        let base = std::env::var("APPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("."));
        return base.join(APP_ID).join("telemetry.sqlite");
    }
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        return std::path::PathBuf::from(home)
            .join("Library/Application Support")
            .join(APP_ID)
            .join("telemetry.sqlite");
    }
    let base = std::env::var("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            std::path::PathBuf::from(home).join(".local/share")
        });
    base.join(APP_ID).join("telemetry.sqlite")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().expect("store")
    }

    fn run(
        store: &Store,
        run_id: &str,
        thread: &str,
        corrective: bool,
        outcome: &str,
        input: i64,
        output: i64,
    ) {
        store
            .record(
                &Event::new(RUN_START)
                    .run(run_id)
                    .thread(thread)
                    .project("C:/work")
                    .session(run_id)
                    .model("test-model")
                    .provider("test-provider")
                    .detail(serde_json::json!({ "intent": "execute", "mode": "build", "corrective": corrective })),
            )
            .expect("start");
        store
            .record(
                &Event::new(RUN_END)
                    .run(run_id)
                    .thread(thread)
                    .project("C:/work")
                    .status(outcome)
                    .duration_ms(1_000)
                    .tokens(input, output, 0)
                    .run_counts(3, 7),
            )
            .expect("end");
    }

    #[test]
    fn records_and_summarises_runs() {
        let store = store();
        run(&store, "r1", "t1", false, OUTCOME_VERIFIED, 1_000, 200);
        run(&store, "r2", "t1", true, OUTCOME_ERROR, 500, 100);
        let summary = store.summary(0, None).expect("summary");
        assert_eq!(summary.runs, 2);
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.verified, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.corrected, 1);
        assert_eq!(summary.threads_with_followup, 1);
        assert_eq!(summary.input_tokens, 1_500);
        assert!((summary.correction_rate - 1.0).abs() < 1e-9);
    }

    #[test]
    fn hashes_ids_and_never_stores_the_raw_value() {
        let store = store();
        run(&store, "secret-run", "thread-1", false, OUTCOME_DONE, 1, 1);
        let rows = store.recent(10, None).expect("recent");
        let serialized = serde_json::to_string(&rows).expect("json");
        assert!(!serialized.contains("secret-run"));
        assert!(!serialized.contains("thread-1"));
        assert!(rows
            .iter()
            .all(|row| row.run_hash.as_deref().map(str::len) == Some(16)));
    }

    #[test]
    fn tool_stats_read_only_shape() {
        let store = store();
        store
            .record(
                &Event::new(TOOL_CALL)
                    .name("read_file")
                    .status("ok")
                    .duration_ms(10),
            )
            .expect("ok");
        store
            .record(
                &Event::new(TOOL_CALL)
                    .name("run_command")
                    .status("error")
                    .duration_ms(30)
                    .error_kind("timeout"),
            )
            .expect("error");
        let stats = store.tool_stats(0, None).expect("stats");
        let run_command = stats.iter().find(|s| s.name == "run_command").expect("row");
        assert_eq!(run_command.calls, 1);
        assert_eq!(run_command.failures, 1);
        assert_eq!(run_command.p95_ms, 30);
        assert_eq!(run_command.top_error.as_deref(), Some("timeout"));
    }

    #[test]
    fn correction_needs_continuation_and_two_points() {
        assert!(!classify_prompt("no", false).corrective);
        assert!(!classify_prompt("no", true).corrective);
        let signal = classify_prompt("still broken, the build fails again", true);
        assert!(signal.corrective);
        assert!(signal.signals >= 3);
        assert!(!classify_prompt("Add a settings page", true).corrective);
    }

    #[test]
    fn error_classes_are_shapes_not_messages() {
        assert_eq!(
            classify_tool_output("Tool error: x timed out"),
            Some("timeout")
        );
        assert_eq!(classify_tool_output("Tool ok"), None);
        assert_eq!(classify_model_error("HTTP 429 rate limit"), "rate_limit");
        assert_eq!(classify_model_error("HTTP 401"), "auth");
    }

    #[test]
    fn feedback_counts_yes_and_no() {
        let store = store();
        store
            .record(&Event::new(FEEDBACK).status("yes"))
            .expect("yes");
        store
            .record(&Event::new(FEEDBACK).status("no"))
            .expect("no");
        let summary = store.summary(0, None).expect("summary");
        assert_eq!(summary.feedback_yes, 1);
        assert_eq!(summary.feedback_no, 1);
        assert!((summary.satisfaction_rate - 0.5).abs() < 1e-9);
    }

    #[test]
    fn disabled_store_writes_nothing() {
        let store = store();
        store.set_enabled(false).expect("disable");
        store.record(&Event::new(RUN_START)).expect("noop");
        assert_eq!(store.status().expect("status").events, 0);
        store.set_enabled(true).expect("enable");
        store.record(&Event::new(RUN_START)).expect("write");
        assert_eq!(store.status().expect("status").events, 1);
    }

    #[test]
    fn day_keys_are_utc_dates() {
        assert_eq!(day_key(0), "1970-01-01");
        assert_eq!(day_key(86_400_000), "1970-01-02");
    }
}
