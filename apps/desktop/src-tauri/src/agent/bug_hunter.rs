//! Background Bug Hunter: watches the global event bus for agent/app failure
//! patterns (compaction storms, recovery loops, repeated tool failures and
//! provider error storms), persists findings in the global DB, and exposes a
//! small Tauri read/control surface.
//!
//! The detector is intentionally pure: [`Detector`] owns only sliding windows
//! and turns synthetic or live [`BusEvent`]s into [`DetectedFinding`] values.
//! Persistence, project-directory resolution and event publishing live in the
//! thin service layer around it, so the pattern thresholds are unit-testable
//! without an `AppHandle` or a running app.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;

use crate::agent::bots::{BotCreateInput, BotPatch, BotProfile};
use crate::event_bus::BusEvent;
use crate::swarm::persona_route::PersonaRoute;

pub const EVENT_FINDING: &str = "bug_hunter.finding";
pub const EVENT_UPDATED: &str = "bug_hunter.updated";

/// Stable identity of the Bug Hunter Crew member and the role that routes it.
pub const BUG_HUNTER_BOT_NAME: &str = "Bug Hunter";
pub const BUG_HUNTER_ROLE: &str = "bug";

const BUG_HUNTER_BOT_KIND: &str = "bug";
const BUG_HUNTER_SKILL: &str = "bug-hunter";

/// Whether the background Bug Hunter is currently turned on. Kept in sync with
/// the Bug Hunter crew member's `enabled` flag so Crew settings can toggle it.
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn is_bug_hunter_bot(bot: &BotProfile) -> bool {
    bot.kind.eq_ignore_ascii_case(BUG_HUNTER_BOT_KIND)
        || bot.name.eq_ignore_ascii_case(BUG_HUNTER_BOT_NAME)
}

pub(crate) fn sync_enabled_from_bot(bot: &BotProfile) {
    if is_bug_hunter_bot(bot) {
        ENABLED.store(bot.enabled, Ordering::Relaxed);
    }
}

const COMPACTION_WINDOW_MS: u64 = 120_000;
const RECOVERY_WINDOW_MS: u64 = 120_000;
const TOOL_WINDOW_MS: u64 = 120_000;
const ERROR_WINDOW_MS: u64 = 60_000;
const DEDUPE_WINDOW_MS: i64 = 10 * 60 * 1000;
const SCAN_LOOKBACK_MS: u64 = 10 * 60 * 1000;
const PRUNE_TICK_SECS: u64 = 30;
/// One background DB prune per hour (120 thirty-second ticks).
const DB_PRUNE_EVERY_TICKS: u64 = 120;
const MAX_EVIDENCE_ENTRIES: usize = 12;
const MAX_EVIDENCE_TEXT: usize = 400;
const DISMISSED_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;

const RECOVERY_KINDS: &[&str] = &[
    "truncated",
    "empty_turn",
    "output_limit",
    "provider",
    "context",
    "repair",
];

const FAILURE_SIGNATURES: &[&str] = &[
    "empty turn",
    "output token limit",
    "repeated no-progress",
    "context",
    "compaction",
];

/// One finding emitted by the pure detector. The service layer resolves the
/// project directory and writes it to SQLite.
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedFinding {
    pub kind: String,
    pub severity: String,
    pub session_id: String,
    pub title: String,
    pub detail: String,
    pub evidence: Value,
    pub event_ts_ms: u64,
}

#[derive(Debug, Clone)]
struct CompactionEvent {
    ts_ms: u64,
    seq: u64,
    event: String,
}

#[derive(Debug, Clone)]
struct RecoveryEvent {
    ts_ms: u64,
    seq: u64,
    kind: String,
}

#[derive(Debug, Clone)]
struct ToolEvent {
    ts_ms: u64,
    seq: u64,
    event: String,
    error: String,
}

#[derive(Debug, Clone)]
struct ErrorEvent {
    ts_ms: u64,
    seq: u64,
    event: String,
    message: String,
}

#[derive(Debug, Default)]
struct SessionWindows {
    compaction: VecDeque<CompactionEvent>,
    recovery: VecDeque<RecoveryEvent>,
    tools: HashMap<String, VecDeque<ToolEvent>>,
    errors: VecDeque<ErrorEvent>,
}

impl SessionWindows {
    fn prune(&mut self, now_ms: u64) {
        let compaction_cutoff = now_ms.saturating_sub(COMPACTION_WINDOW_MS);
        let recovery_cutoff = now_ms.saturating_sub(RECOVERY_WINDOW_MS);
        let tool_cutoff = now_ms.saturating_sub(TOOL_WINDOW_MS);
        let error_cutoff = now_ms.saturating_sub(ERROR_WINDOW_MS);
        self.compaction.retain(|e| e.ts_ms >= compaction_cutoff);
        self.recovery.retain(|e| e.ts_ms >= recovery_cutoff);
        self.errors.retain(|e| e.ts_ms >= error_cutoff);
        self.tools.retain(|_, queue| {
            queue.retain(|e| e.ts_ms >= tool_cutoff);
            !queue.is_empty()
        });
    }

    fn is_empty(&self) -> bool {
        self.compaction.is_empty()
            && self.recovery.is_empty()
            && self.tools.is_empty()
            && self.errors.is_empty()
    }
}

/// Pure per-session sliding-window detector.
#[derive(Debug, Default)]
pub struct Detector {
    sessions: HashMap<String, SessionWindows>,
}

impl Detector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one bus event. Returns zero or more findings; never performs I/O.
    pub fn ingest(&mut self, evt: &BusEvent) -> Vec<DetectedFinding> {
        if evt.event.starts_with("bug_hunter.") {
            return Vec::new();
        }
        let Some(session_id) = session_id_from(&evt.payload).map(str::to_string) else {
            return Vec::new();
        };

        let windows = self.sessions.entry(session_id.clone()).or_default();
        windows.prune(evt.ts_ms);

        let mut findings = Vec::new();
        match evt.event.as_str() {
            "session.compaction.started"
            | "session.compaction.ended"
            | "session.context.truncated" => {
                if let Some(finding) = detect_compaction(windows, evt, &session_id) {
                    findings.push(finding);
                }
            }
            "session.run.recovery" => {
                findings.extend(detect_recovery(windows, evt, &session_id));
            }
            "session.tool.blocked" | "session.tool.failed" => {
                if let Some(finding) = detect_tool_loop(windows, evt, &session_id) {
                    findings.push(finding);
                }
            }
            "session.error" | "agent-stream:error" | "session.finish" => {
                if let Some(finding) = detect_provider_errors(windows, evt, &session_id) {
                    findings.push(finding);
                }
            }
            _ => {}
        }
        findings
    }

    /// Drop events older than each detector's window and remove empty sessions.
    pub fn prune(&mut self, now_ms: u64) {
        self.sessions.retain(|_, windows| {
            windows.prune(now_ms);
            !windows.is_empty()
        });
    }
}

fn session_id_from(payload: &Value) -> Option<&str> {
    for key in ["session_id", "sessionId", "session"] {
        if let Some(value) = payload.get(key).and_then(|v| v.as_str()) {
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn tool_name_from(payload: &Value) -> String {
    for key in ["name", "tool", "tool_name"] {
        if let Some(value) = payload.get(key).and_then(|v| v.as_str()) {
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    "unknown".to_string()
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push_str("...");
        out
    }
}

fn cap_evidence(mut items: Vec<Value>) -> Value {
    if items.len() > MAX_EVIDENCE_ENTRIES {
        items.drain(0..items.len() - MAX_EVIDENCE_ENTRIES);
    }
    Value::Array(items)
}

fn severity_rank(severity: &str) -> u8 {
    match severity {
        "critical" => 2,
        "warning" => 1,
        _ => 0,
    }
}

fn escalate_severity(current: &str, incoming: &str) -> String {
    if severity_rank(incoming) > severity_rank(current) {
        incoming.to_string()
    } else {
        current.to_string()
    }
}

fn detect_compaction(
    windows: &mut SessionWindows,
    evt: &BusEvent,
    session_id: &str,
) -> Option<DetectedFinding> {
    windows.compaction.push_back(CompactionEvent {
        ts_ms: evt.ts_ms,
        seq: evt.seq,
        event: evt.event.clone(),
    });
    let started = windows
        .compaction
        .iter()
        .filter(|e| e.event == "session.compaction.started")
        .count();
    let ended = windows
        .compaction
        .iter()
        .filter(|e| e.event == "session.compaction.ended")
        .count();
    let truncated = windows
        .compaction
        .iter()
        .filter(|e| e.event == "session.context.truncated")
        .count();
    let total = windows.compaction.len();

    if total < 3 && truncated < 2 {
        return None;
    }

    let severity = if started >= 3 { "critical" } else { "warning" };
    let title = if started >= 3 {
        format!("Compaction loop: {started} compactions started within 120s")
    } else if truncated >= 2 {
        format!("Compaction loop: {truncated} context truncations within 120s")
    } else {
        format!("Compaction loop: {total} compaction/truncation events within 120s")
    };
    let detail = format!(
        "Session {session_id} emitted {total} compaction/truncation events in 120s \
         ({started} started, {ended} ended, {truncated} context truncations)."
    );
    let evidence = cap_evidence(
        windows
            .compaction
            .iter()
            .map(|e| {
                json!({
                    "event": e.event,
                    "seq": e.seq,
                    "ts_ms": e.ts_ms,
                })
            })
            .collect(),
    );

    Some(DetectedFinding {
        kind: "compaction_loop".to_string(),
        severity: severity.to_string(),
        session_id: session_id.to_string(),
        title,
        detail,
        evidence,
        event_ts_ms: evt.ts_ms,
    })
}

fn detect_recovery(
    windows: &mut SessionWindows,
    evt: &BusEvent,
    session_id: &str,
) -> Vec<DetectedFinding> {
    let kind = evt
        .payload
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .trim()
        .to_ascii_lowercase();
    windows.recovery.push_back(RecoveryEvent {
        ts_ms: evt.ts_ms,
        seq: evt.seq,
        kind: kind.clone(),
    });

    let mut findings = Vec::new();
    let counted: Vec<&RecoveryEvent> = windows
        .recovery
        .iter()
        .filter(|e| RECOVERY_KINDS.contains(&e.kind.as_str()))
        .collect();
    let counted_count = counted.len();
    let output_limit_count = counted.iter().filter(|e| e.kind == "output_limit").count();
    let is_loop = kind == "loop";

    if is_loop || counted_count >= 3 {
        let severity = if is_loop || counted_count >= 4 {
            "critical"
        } else {
            "warning"
        };
        let title = if is_loop {
            "Recovery loop: model loop detected".to_string()
        } else {
            format!("Recovery loop: {counted_count} recovery events within 120s")
        };
        let detail = if is_loop {
            format!(
                "Session {session_id} reported a `session.run.recovery` event with kind `loop`."
            )
        } else {
            format!(
                "Session {session_id} emitted {counted_count} counted recovery events in 120s \
                 ({output_limit_count} output-limit)."
            )
        };
        let evidence = cap_evidence(
            windows
                .recovery
                .iter()
                .filter(|e| e.kind == "loop" || RECOVERY_KINDS.contains(&e.kind.as_str()))
                .map(|e| {
                    json!({
                        "event": "session.run.recovery",
                        "kind": e.kind,
                        "seq": e.seq,
                        "ts_ms": e.ts_ms,
                    })
                })
                .collect(),
        );
        findings.push(DetectedFinding {
            kind: "recovery_loop".to_string(),
            severity: severity.to_string(),
            session_id: session_id.to_string(),
            title,
            detail,
            evidence,
            event_ts_ms: evt.ts_ms,
        });
    }

    if output_limit_count >= 2 {
        let severity = if output_limit_count >= 3 {
            "critical"
        } else {
            "warning"
        };
        let evidence = cap_evidence(
            windows
                .recovery
                .iter()
                .filter(|e| e.kind == "output_limit")
                .map(|e| {
                    json!({
                        "event": "session.run.recovery",
                        "kind": e.kind,
                        "seq": e.seq,
                        "ts_ms": e.ts_ms,
                    })
                })
                .collect(),
        );
        findings.push(DetectedFinding {
            kind: "output_limit_loop".to_string(),
            severity: severity.to_string(),
            session_id: session_id.to_string(),
            title: format!(
                "Output limit loop: {output_limit_count} output-limit recoveries within 120s"
            ),
            detail: format!(
                "Session {session_id} hit the output token limit {output_limit_count} times \
                 within 120s."
            ),
            evidence,
            event_ts_ms: evt.ts_ms,
        });
    }

    findings
}

fn detect_tool_loop(
    windows: &mut SessionWindows,
    evt: &BusEvent,
    session_id: &str,
) -> Option<DetectedFinding> {
    let tool = tool_name_from(&evt.payload);
    let raw_error = evt
        .payload
        .get("error")
        .or_else(|| evt.payload.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let error = truncate_text(raw_error, MAX_EVIDENCE_TEXT);
    let queue = windows.tools.entry(tool.clone()).or_default();
    queue.push_back(ToolEvent {
        ts_ms: evt.ts_ms,
        seq: evt.seq,
        event: evt.event.clone(),
        error: error.clone(),
    });
    let count = queue.len();
    let identical_failed = if evt.event == "session.tool.failed" && !error.is_empty() {
        queue
            .iter()
            .filter(|e| e.event == "session.tool.failed" && e.error == error)
            .count()
    } else {
        0
    };

    if count < 3 && identical_failed < 2 {
        return None;
    }

    let severity = if count >= 4 || identical_failed >= 3 {
        "critical"
    } else {
        "warning"
    };
    let title = if identical_failed >= 2 && count < 3 {
        format!("Tool loop: {tool} repeated the same failure")
    } else {
        format!("Tool loop: {tool} failed/blocked {count} times")
    };
    let detail = format!(
        "Tool `{tool}` produced {count} blocked/failed events in 120s for session {session_id} \
         ({identical_failed} identical failed error(s))."
    );
    let evidence = cap_evidence(
        queue
            .iter()
            .map(|e| {
                json!({
                    "event": e.event,
                    "tool": tool,
                    "seq": e.seq,
                    "ts_ms": e.ts_ms,
                    "error": e.error,
                })
            })
            .collect(),
    );

    Some(DetectedFinding {
        kind: "tool_loop".to_string(),
        severity: severity.to_string(),
        session_id: session_id.to_string(),
        title,
        detail,
        evidence,
        event_ts_ms: evt.ts_ms,
    })
}

fn payload_is_failed_finish(event: &str, payload: &Value) -> bool {
    if event != "session.finish" {
        return false;
    }
    if payload
        .get("failed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    if let Some(status) = payload.get("status").and_then(|v| v.as_str()) {
        if matches!(
            status.to_ascii_lowercase().as_str(),
            "failed" | "error" | "exhausted" | "interrupted"
        ) {
            return true;
        }
    }
    if let Some(finish) = payload.get("finish").and_then(|v| v.as_str()) {
        if matches!(
            finish.to_ascii_lowercase().as_str(),
            "error" | "failed" | "exhausted"
        ) {
            return true;
        }
    }
    if let Some(error) = payload.get("error").and_then(|v| v.as_str()) {
        if !error.trim().is_empty() {
            return true;
        }
    }
    false
}

fn extract_message(payload: &Value) -> String {
    for key in [
        "message",
        "error",
        "reason",
        "detail",
        "explanation",
        "summary",
    ] {
        if let Some(text) = payload.get(key).and_then(|v| v.as_str()) {
            if !text.trim().is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn failure_signature(message: &str) -> Option<&'static str> {
    let lower = message.to_ascii_lowercase();
    FAILURE_SIGNATURES
        .iter()
        .copied()
        .find(|signature| lower.contains(signature))
}

fn detect_provider_errors(
    windows: &mut SessionWindows,
    evt: &BusEvent,
    session_id: &str,
) -> Option<DetectedFinding> {
    let event = evt.event.as_str();
    let is_error_event = event == "session.error" || event == "agent-stream:error";
    let failed_finish = payload_is_failed_finish(event, &evt.payload);
    if !is_error_event && !failed_finish {
        return None;
    }

    let message = extract_message(&evt.payload);
    let bounded_message = truncate_text(&message, MAX_EVIDENCE_TEXT);
    if is_error_event {
        windows.errors.push_back(ErrorEvent {
            ts_ms: evt.ts_ms,
            seq: evt.seq,
            event: event.to_string(),
            message: bounded_message.clone(),
        });
    }
    let count = windows.errors.len();
    let signature = failure_signature(&message);
    let terminal = event == "agent-stream:error" || failed_finish;

    let (severity, title, detail) = if let Some(signature) = signature.filter(|_| terminal) {
        (
            "critical",
            format!("Provider error storm: terminal failure signature `{signature}`"),
            format!(
                "Terminal failure event `{event}` for session {session_id} matched failure \
                 signature `{signature}`: {bounded_message}"
            ),
        )
    } else if is_error_event && count >= 2 {
        let severity = if count >= 3 { "critical" } else { "warning" };
        (
            severity,
            format!("Provider error storm: {count} errors within 60s"),
            format!(
                "Session {session_id} emitted {count} error events in 60s. Latest: \
                 {bounded_message}"
            ),
        )
    } else {
        return None;
    };

    let mut evidence_items: Vec<Value> = windows
        .errors
        .iter()
        .map(|e| {
            json!({
                "event": e.event,
                "seq": e.seq,
                "ts_ms": e.ts_ms,
                "message": e.message,
            })
        })
        .collect();
    if failed_finish {
        evidence_items.push(json!({
            "event": event,
            "seq": evt.seq,
            "ts_ms": evt.ts_ms,
            "message": bounded_message,
            "terminal": true,
        }));
    }

    Some(DetectedFinding {
        kind: "provider_error_storm".to_string(),
        severity: severity.to_string(),
        session_id: session_id.to_string(),
        title,
        detail,
        evidence: cap_evidence(evidence_items),
        event_ts_ms: evt.ts_ms,
    })
}

// ---------------------------------------------------------------------------
// Persistence / Tauri surface
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BugHunterFinding {
    pub id: String,
    pub kind: String,
    pub severity: String,
    pub session_id: Option<String>,
    pub project_dir: Option<String>,
    pub title: String,
    pub detail: String,
    pub occurrences: u64,
    pub detected_at_ms: i64,
    pub updated_at_ms: i64,
    pub dismissed_at_ms: Option<i64>,
}

#[derive(Debug, Clone)]
struct PersistedFinding {
    finding: BugHunterFinding,
    created: bool,
}

fn ensure_schema(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS bug_hunter_findings (
           id TEXT PRIMARY KEY,
           kind TEXT NOT NULL,
           severity TEXT NOT NULL,
           session_id TEXT,
           project_dir TEXT,
           title TEXT NOT NULL,
           detail TEXT NOT NULL,
           evidence_json TEXT NOT NULL,
           occurrences INTEGER NOT NULL DEFAULT 1,
           detected_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL,
           dismissed_at_ms INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_bug_hunter_findings_active
           ON bug_hunter_findings (kind, session_id, dismissed_at_ms, updated_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_bug_hunter_findings_updated
           ON bug_hunter_findings (updated_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_bug_hunter_findings_dismissed
           ON bug_hunter_findings (dismissed_at_ms);",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

fn upsert_finding_on_conn(
    conn: &rusqlite::Connection,
    finding: &DetectedFinding,
    project_dir: Option<&str>,
    now_ms: i64,
) -> Result<PersistedFinding, String> {
    let evidence_json =
        serde_json::to_string(&finding.evidence).unwrap_or_else(|_| "[]".to_string());
    let existing: Option<(String, String, i64, i64, Option<String>)> = conn
        .query_row(
            "SELECT id, severity, occurrences, detected_at_ms, project_dir
             FROM bug_hunter_findings
             WHERE kind = ?1
               AND session_id IS ?2
               AND dismissed_at_ms IS NULL
               AND updated_at_ms >= ?3
             ORDER BY updated_at_ms DESC, detected_at_ms DESC
             LIMIT 1",
            params![
                &finding.kind,
                &finding.session_id,
                now_ms.saturating_sub(DEDUPE_WINDOW_MS),
            ],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if let Some((id, old_severity, old_occurrences, detected_at_ms, old_project_dir)) = existing {
        let severity = escalate_severity(&old_severity, &finding.severity);
        let occurrences = old_occurrences.max(0) as u64 + 1;
        conn.execute(
            "UPDATE bug_hunter_findings
             SET severity = ?1,
                 project_dir = COALESCE(?2, project_dir),
                 title = ?3,
                 detail = ?4,
                 evidence_json = ?5,
                 occurrences = ?6,
                 updated_at_ms = ?7
             WHERE id = ?8",
            params![
                &severity,
                project_dir,
                &finding.title,
                &finding.detail,
                &evidence_json,
                occurrences as i64,
                now_ms,
                &id,
            ],
        )
        .map_err(|e| e.to_string())?;
        let resolved_project_dir = project_dir.map(str::to_string).or(old_project_dir);
        return Ok(PersistedFinding {
            finding: BugHunterFinding {
                id,
                kind: finding.kind.clone(),
                severity,
                session_id: Some(finding.session_id.clone()),
                project_dir: resolved_project_dir,
                title: finding.title.clone(),
                detail: finding.detail.clone(),
                occurrences,
                detected_at_ms,
                updated_at_ms: now_ms,
                dismissed_at_ms: None,
            },
            created: false,
        });
    }

    let id = format!("bug-{}", uuid::Uuid::new_v4());
    conn.execute(
        "INSERT INTO bug_hunter_findings
           (id, kind, severity, session_id, project_dir, title, detail, evidence_json,
            occurrences, detected_at_ms, updated_at_ms, dismissed_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?9, NULL)",
        params![
            &id,
            &finding.kind,
            &finding.severity,
            &finding.session_id,
            project_dir,
            &finding.title,
            &finding.detail,
            &evidence_json,
            now_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(PersistedFinding {
        finding: BugHunterFinding {
            id,
            kind: finding.kind.clone(),
            severity: finding.severity.clone(),
            session_id: Some(finding.session_id.clone()),
            project_dir: project_dir.map(str::to_string),
            title: finding.title.clone(),
            detail: finding.detail.clone(),
            occurrences: 1,
            detected_at_ms: now_ms,
            updated_at_ms: now_ms,
            dismissed_at_ms: None,
        },
        created: true,
    })
}

fn row_to_finding(row: &rusqlite::Row<'_>) -> rusqlite::Result<BugHunterFinding> {
    Ok(BugHunterFinding {
        id: row.get(0)?,
        kind: row.get(1)?,
        severity: row.get(2)?,
        session_id: row.get(3)?,
        project_dir: row.get(4)?,
        title: row.get(5)?,
        detail: row.get(6)?,
        occurrences: row.get::<_, i64>(7)?.max(0) as u64,
        detected_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
        dismissed_at_ms: row.get(10)?,
    })
}

fn list_findings_on_conn(
    conn: &rusqlite::Connection,
    include_dismissed: bool,
) -> Result<Vec<BugHunterFinding>, String> {
    let sql = if include_dismissed {
        "SELECT id, kind, severity, session_id, project_dir, title, detail,
                occurrences, detected_at_ms, updated_at_ms, dismissed_at_ms
         FROM bug_hunter_findings
         ORDER BY updated_at_ms DESC, detected_at_ms DESC"
    } else {
        "SELECT id, kind, severity, session_id, project_dir, title, detail,
                occurrences, detected_at_ms, updated_at_ms, dismissed_at_ms
         FROM bug_hunter_findings
         WHERE dismissed_at_ms IS NULL
         ORDER BY updated_at_ms DESC, detected_at_ms DESC"
    };
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_finding)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn prune_old_rows(conn: &rusqlite::Connection, now_ms: i64) -> Result<u64, String> {
    let cutoff = now_ms.saturating_sub(DISMISSED_RETENTION_MS);
    let deleted = conn
        .execute(
            "DELETE FROM bug_hunter_findings
             WHERE dismissed_at_ms IS NOT NULL AND dismissed_at_ms < ?1",
            params![cutoff],
        )
        .map_err(|e| e.to_string())?;
    Ok(deleted as u64)
}

fn resolve_project_dir(session_id: &str, payload: Option<&Value>) -> Option<String> {
    if let Some(payload) = payload {
        for key in ["project_dir", "dir"] {
            if let Some(dir) = payload.get(key).and_then(|v| v.as_str()) {
                if !dir.trim().is_empty() {
                    return Some(dir.to_string());
                }
            }
        }
    }
    crate::agent::harness::SESSIONS
        .lock()
        .get(session_id)
        .map(|state| state.dir.clone())
        .filter(|dir| !dir.is_empty())
}

fn persist_detected(
    app: &AppHandle,
    finding: &DetectedFinding,
    project_dir: Option<&str>,
) -> Result<PersistedFinding, String> {
    let conn = db_conn(app)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    upsert_finding_on_conn(&conn, finding, project_dir, now_ms)
}

fn publish_persisted(persisted: &PersistedFinding) {
    let f = &persisted.finding;
    crate::event_bus::publish(
        EVENT_FINDING,
        json!({
            "id": &f.id,
            "kind": &f.kind,
            "severity": &f.severity,
            "session_id": &f.session_id,
            "project_dir": &f.project_dir,
            "title": &f.title,
            "detail": &f.detail,
            "occurrences": f.occurrences,
            "detected_at_ms": f.detected_at_ms,
            "updated_at_ms": f.updated_at_ms,
            "created": persisted.created,
        }),
    );
}

fn process_event(app: &AppHandle, detector: &mut Detector, evt: &BusEvent) {
    if !is_enabled() {
        return;
    }
    if evt.event.starts_with("bug_hunter.") {
        return;
    }
    let findings = detector.ingest(evt);
    if findings.is_empty() {
        return;
    }
    let project_dir = findings
        .first()
        .and_then(|finding| resolve_project_dir(&finding.session_id, Some(&evt.payload)));
    let mut emitted = 0usize;
    for finding in &findings {
        match persist_detected(app, finding, project_dir.as_deref()) {
            Ok(persisted) => {
                publish_persisted(&persisted);
                emitted += 1;
            }
            Err(error) => tracing::warn!(
                target: "haru_lib::agent::bug_hunter",
                %error,
                kind = %finding.kind,
                "failed to persist bug hunter finding"
            ),
        }
    }
    if emitted > 0 {
        crate::event_bus::publish(EVENT_UPDATED, json!({ "count": emitted }));
    }
}

/// Start the background bug hunter. Non-blocking: the event loop runs on a
/// Tauri async-runtime task and returns immediately from setup.
pub fn init(app: &AppHandle) {
    let app = app.clone();
    // Seed the Bug Hunter crew member before the loop starts so it is always
    // present in the Crew roster, and restore its on/off state from the bot row.
    {
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Ok(conn) = db_conn(&app) {
            let dir = resolve_setup_dir(&app, None);
            let route = crate::swarm::persona_route::resolve_role_route(BUG_HUNTER_ROLE)
                .ok()
                .flatten();
            if let Ok(bot) = seed_crew_member_conn(&conn, &dir, route.as_ref(), now_ms) {
                ENABLED.store(bot.enabled, Ordering::Relaxed);
            }
        }
    }
    let mut rx = crate::event_bus::subscribe();
    tauri::async_runtime::spawn(async move {
        let mut detector = Detector::new();
        let mut tick = tokio::time::interval(Duration::from_secs(PRUNE_TICK_SECS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut ticks: u64 = 0;
        loop {
            tokio::select! {
                recv = rx.recv() => match recv {
                    Ok(evt) => process_event(&app, &mut detector, &evt),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            target: "haru_lib::agent::bug_hunter",
                            skipped,
                            "bug hunter lagged behind the event bus"
                        );
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
                _ = tick.tick() => {
                    let now_ms = chrono::Utc::now().timestamp_millis();
                    detector.prune(now_ms.max(0) as u64);
                    ticks = ticks.wrapping_add(1);
                    // Dismissed findings expire after a week. Pruning them in
                    // the background keeps the table bounded even when the
                    // dashboard never runs a manual scan.
                    if ticks % DB_PRUNE_EVERY_TICKS == 1 {
                        prune_findings_in_background(&app, now_ms);
                    }
                }
            }
        }
    });
}

fn prune_findings_in_background(app: &AppHandle, now_ms: i64) {
    let result = db_conn(app).and_then(|conn| prune_old_rows(&conn, now_ms));
    match result {
        Ok(deleted) if deleted > 0 => tracing::debug!(
            target: "haru_lib::agent::bug_hunter",
            deleted,
            "pruned expired dismissed bug hunter findings"
        ),
        Ok(_) => {}
        Err(error) => tracing::warn!(
            target: "haru_lib::agent::bug_hunter",
            %error,
            "failed to prune expired bug hunter findings"
        ),
    }
}

#[tauri::command]
pub fn bug_hunter_list(
    app: AppHandle,
    include_dismissed: Option<bool>,
) -> Result<Vec<BugHunterFinding>, String> {
    let conn = db_conn(&app)?;
    list_findings_on_conn(&conn, include_dismissed.unwrap_or(false))
}

#[tauri::command]
pub fn bug_hunter_dismiss(app: AppHandle, id: String) -> Result<(), String> {
    let conn = db_conn(&app)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let changed = conn
        .execute(
            "UPDATE bug_hunter_findings
             SET dismissed_at_ms = ?1, updated_at_ms = ?1
             WHERE id = ?2",
            params![now_ms, &id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err(format!("Bug hunter finding not found: {id}"));
    }
    crate::event_bus::publish(EVENT_UPDATED, json!({ "dismissed": id }));
    Ok(())
}

#[tauri::command]
pub fn bug_hunter_clear(app: AppHandle) -> Result<u64, String> {
    let conn = db_conn(&app)?;
    let deleted = conn
        .execute("DELETE FROM bug_hunter_findings", rusqlite::params![])
        .map_err(|e| e.to_string())?;
    crate::event_bus::publish(EVENT_UPDATED, json!({ "cleared": deleted }));
    Ok(deleted as u64)
}

#[tauri::command]
pub fn bug_hunter_scan(
    app: AppHandle,
    _dir: Option<String>,
) -> Result<Vec<BugHunterFinding>, String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let now_u = now_ms.max(0) as u64;
    let lookback_cutoff = now_u.saturating_sub(SCAN_LOOKBACK_MS);
    let events = crate::event_bus::replay_after_limit(0, 5000);

    let mut detector = Detector::new();
    let mut pending: Vec<(DetectedFinding, Option<String>)> = Vec::new();
    for evt in &events {
        if evt.event.starts_with("bug_hunter.") || evt.ts_ms < lookback_cutoff {
            continue;
        }
        let produced = detector.ingest(evt);
        if produced.is_empty() {
            continue;
        }
        let project_dir = resolve_project_dir(&produced[0].session_id, Some(&evt.payload));
        for finding in produced {
            pending.push((finding, project_dir.clone()));
        }
    }

    let conn = db_conn(&app)?;
    let _ = prune_old_rows(&conn, now_ms);
    let mut emitted = 0usize;
    for (finding, project_dir) in &pending {
        match upsert_finding_on_conn(&conn, finding, project_dir.as_deref(), now_ms) {
            Ok(persisted) => {
                publish_persisted(&persisted);
                emitted += 1;
            }
            Err(error) => tracing::warn!(
                target: "haru_lib::agent::bug_hunter",
                %error,
                kind = %finding.kind,
                "failed to persist scanned bug hunter finding"
            ),
        }
    }
    if emitted > 0 {
        crate::event_bus::publish(EVENT_UPDATED, json!({ "count": emitted, "scan": true }));
    }
    list_findings_on_conn(&conn, false)
}

// ---------------------------------------------------------------------------
// Crew member setup
// ---------------------------------------------------------------------------

/// Result of [`bug_hunter_setup`]: a real, openable Crew member and its direct
/// room with the user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BugHunterSetup {
    pub bot_id: String,
    pub bot_name: String,
    pub room_id: String,
    pub room_title: String,
    pub created_bot: bool,
    pub created_room: bool,
}

fn bug_hunter_persona() -> String {
    format!(
        "You are Bug Hunter, Aleph's persistent defect specialist. Load the `{BUG_HUNTER_SKILL}` \
         skill with the skill tool before reproducing anything, then follow it exactly: \
         reproduce with the exact command and output, isolate the smallest root cause with \
         file:line, add a regression test that fails before and passes after, make the minimal \
         fix with no unrelated refactor, and verify the original failing command plus the \
         nearest suite. End every report with FIXED or BLOCKED. Never weaken, skip or delete a \
         test to get green, and never touch vendored/reference trees, generated files, release \
         artifacts or secrets."
    )
}

/// The project the member works in: an explicit dir, otherwise the global
/// default workspace (never a repository unless explicitly selected).
fn resolve_setup_dir(app: &AppHandle, explicit: Option<&str>) -> String {
    if let Some(dir) = explicit.map(str::trim).filter(|dir| !dir.is_empty()) {
        return dir.to_string();
    }
    if let Ok(workspace) = crate::projects::ensure_default_workspace(app) {
        if !workspace.path.trim().is_empty() {
            return workspace.path;
        }
    }
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string())
}

/// Find or create the Bug Hunter bot. An existing member is repaired
/// (dir, persona, role pin) rather than duplicated; an explicit disabled state
/// is preserved so turning it off in Crew settings sticks.
fn ensure_bug_hunter_bot_conn(
    conn: &Connection,
    dir: &str,
    route: Option<&PersonaRoute>,
    now_ms: i64,
) -> Result<(BotProfile, bool), String> {
    if let Some(bot) = crate::agent::bots::find_bot_optional_conn(conn, BUG_HUNTER_BOT_NAME)? {
        let mut patch = BotPatch::default();
        let mut changed = false;
        if bot.dir.trim().is_empty() {
            patch.dir = Some(dir.to_string());
            changed = true;
        }
        if bot.persona.trim().is_empty() {
            patch.persona = Some(bug_hunter_persona());
            changed = true;
        }
        if let Some(route) = route {
            if bot.provider.as_deref() != Some(route.provider.as_str())
                || bot.model.as_deref() != Some(route.model.as_str())
            {
                patch.provider = Some(Some(route.provider.clone()));
                patch.model = Some(Some(route.model.clone()));
                changed = true;
            }
        }
        if changed {
            let updated = crate::agent::bots::update_bot_conn(conn, &bot.id, patch, now_ms)?;
            sync_enabled_from_bot(&updated);
            return Ok((updated, false));
        }
        sync_enabled_from_bot(&bot);
        return Ok((bot, false));
    }

    let input = BotCreateInput {
        name: BUG_HUNTER_BOT_NAME.to_string(),
        persona: bug_hunter_persona(),
        kind: BUG_HUNTER_BOT_KIND.to_string(),
        provider: route.map(|route| route.provider.clone()),
        model: route.map(|route| route.model.clone()),
        effort: None,
        variant: None,
        fallback_models: Vec::new(),
        dir: dir.to_string(),
        max_turns: None,
        // An empty avatar id falls back to the default Crew avatar.
        avatar: String::new(),
        memory_enabled: true,
        memory_notes: String::new(),
        permission_level: "edits".to_string(),
        allowed_tools: Vec::new(),
        denied_tools: Vec::new(),
    };
    let bot = crate::agent::bots::create_bot_conn(conn, input, now_ms)?;
    sync_enabled_from_bot(&bot);
    Ok((bot, true))
}

/// Ensure the Bug Hunter crew member exists without changing its enabled state
/// or provider/model pin. Used by Crew listing and app startup so the member is
/// always present in the roster and can be toggled from Crew settings.
pub(crate) fn seed_crew_member_conn(
    conn: &Connection,
    dir: &str,
    route: Option<&PersonaRoute>,
    now_ms: i64,
) -> Result<BotProfile, String> {
    if let Some(bot) = crate::agent::bots::find_bot_optional_conn(conn, BUG_HUNTER_BOT_NAME)? {
        let mut patch = BotPatch::default();
        let mut changed = false;
        if bot.dir.trim().is_empty() {
            patch.dir = Some(dir.to_string());
            changed = true;
        }
        if bot.persona.trim().is_empty() {
            patch.persona = Some(bug_hunter_persona());
            changed = true;
        }
        if !bot.kind.eq_ignore_ascii_case(BUG_HUNTER_BOT_KIND) {
            patch.kind = Some(BUG_HUNTER_BOT_KIND.to_string());
            changed = true;
        }
        if changed {
            let updated = crate::agent::bots::update_bot_conn(conn, &bot.id, patch, now_ms)?;
            sync_enabled_from_bot(&updated);
            return Ok(updated);
        }
        sync_enabled_from_bot(&bot);
        return Ok(bot);
    }
    let input = BotCreateInput {
        name: BUG_HUNTER_BOT_NAME.to_string(),
        persona: bug_hunter_persona(),
        kind: BUG_HUNTER_BOT_KIND.to_string(),
        provider: route.map(|route| route.provider.clone()),
        model: route.map(|route| route.model.clone()),
        effort: None,
        variant: None,
        fallback_models: Vec::new(),
        dir: dir.to_string(),
        max_turns: None,
        avatar: String::new(),
        memory_enabled: true,
        memory_notes: String::new(),
        permission_level: "edits".to_string(),
        allowed_tools: Vec::new(),
        denied_tools: Vec::new(),
    };
    let bot = crate::agent::bots::create_bot_conn(conn, input, now_ms)?;
    sync_enabled_from_bot(&bot);
    Ok(bot)
}

fn set_enabled_conn(
    conn: &Connection,
    dir: &str,
    route: Option<&PersonaRoute>,
    enabled: bool,
    now_ms: i64,
) -> Result<BotProfile, String> {
    let bot = seed_crew_member_conn(conn, dir, route, now_ms)?;
    let updated = crate::agent::bots::update_bot_conn(
        conn,
        &bot.id,
        BotPatch {
            enabled: Some(enabled),
            ..Default::default()
        },
        now_ms,
    )?;
    ENABLED.store(updated.enabled, Ordering::Relaxed);
    Ok(updated)
}

fn ensure_bug_hunter_setup_conn(
    conn: &Connection,
    dir: &str,
    route: Option<PersonaRoute>,
    now_ms: i64,
) -> Result<BugHunterSetup, String> {
    let (bot, created_bot) = ensure_bug_hunter_bot_conn(conn, dir, route.as_ref(), now_ms)?;
    let (room, created_room) =
        crate::agent::crew_rooms::ensure_direct_room_with_user_conn(conn, &bot.id, dir, now_ms)?;
    Ok(BugHunterSetup {
        bot_id: bot.id,
        bot_name: bot.name,
        room_id: room.id,
        room_title: room.name,
        created_bot,
        created_room,
    })
}

/// Ensure the Bug Hunter Crew member and its direct room exist, repairing a
/// partial setup instead of duplicating it, and return the ids the UI opens.
///
/// The Bug Hunter role's configured provider/model is pinned on the member so
/// its runs use it; when no role is configured the app default applies. A
/// configured-but-unusable role model is an error, never a silent fallback.
#[tauri::command]
pub fn bug_hunter_setup(app: AppHandle, dir: Option<String>) -> Result<BugHunterSetup, String> {
    let dir = resolve_setup_dir(&app, dir.as_deref());
    let route = crate::swarm::persona_route::resolve_role_route(BUG_HUNTER_ROLE)?;
    let conn = db_conn(&app)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let setup = ensure_bug_hunter_setup_conn(&conn, &dir, route, now_ms)?;
    crate::event_bus::publish(
        EVENT_UPDATED,
        json!({
            "setup": true,
            "bot_id": &setup.bot_id,
            "room_id": &setup.room_id,
            "created_bot": setup.created_bot,
            "created_room": setup.created_room,
        }),
    );
    Ok(setup)
}

/// Current Bug Hunter crew member state for Crew settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BugHunterState {
    pub bot_id: String,
    pub bot_name: String,
    pub enabled: bool,
    pub dir: String,
}

#[tauri::command]
pub fn bug_hunter_state(app: AppHandle) -> Result<BugHunterState, String> {
    let conn = db_conn(&app)?;
    let dir = resolve_setup_dir(&app, None);
    let route = crate::swarm::persona_route::resolve_role_route(BUG_HUNTER_ROLE)
        .ok()
        .flatten();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let bot = seed_crew_member_conn(&conn, &dir, route.as_ref(), now_ms)?;
    ENABLED.store(bot.enabled, Ordering::Relaxed);
    Ok(BugHunterState {
        bot_id: bot.id,
        bot_name: bot.name,
        enabled: bot.enabled,
        dir: bot.dir,
    })
}

/// Turn the Bug Hunter crew member (and its background detector) on or off.
#[tauri::command]
pub fn bug_hunter_set_enabled(app: AppHandle, enabled: bool) -> Result<BugHunterState, String> {
    let conn = db_conn(&app)?;
    let dir = resolve_setup_dir(&app, None);
    let route = crate::swarm::persona_route::resolve_role_route(BUG_HUNTER_ROLE)
        .ok()
        .flatten();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let bot = set_enabled_conn(&conn, &dir, route.as_ref(), enabled, now_ms)?;
    crate::event_bus::publish(
        EVENT_UPDATED,
        json!({ "enabled": bot.enabled, "bot_id": &bot.id }),
    );
    Ok(BugHunterState {
        bot_id: bot.id,
        bot_name: bot.name,
        enabled: bot.enabled,
        dir: bot.dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evt(event: &str, session: &str, ts_ms: u64, seq: u64, payload: Value) -> BusEvent {
        let mut payload = payload;
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("session_id".to_string(), json!(session));
        }
        BusEvent {
            event: event.to_string(),
            payload,
            seq,
            ts_ms,
        }
    }

    fn test_conn() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory sqlite");
        ensure_schema(&conn).expect("bug hunter schema");
        conn
    }

    fn test_crew_conn() -> rusqlite::Connection {
        let conn = test_conn();
        crate::agent::crew_rooms::ensure_crew_rooms_schema(&conn).expect("crew rooms schema");
        conn
    }

    fn bot_input(name: &str, dir: &str) -> BotCreateInput {
        BotCreateInput {
            name: name.to_string(),
            persona: String::new(),
            kind: "bug".to_string(),
            provider: None,
            model: None,
            effort: None,
            variant: None,
            fallback_models: Vec::new(),
            dir: dir.to_string(),
            max_turns: None,
            avatar: String::new(),
            memory_enabled: true,
            memory_notes: String::new(),
            permission_level: "edits".to_string(),
            allowed_tools: Vec::new(),
            denied_tools: Vec::new(),
        }
    }

    #[test]
    fn schema_has_dismissed_index_for_background_pruning() {
        let conn = test_conn();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                  WHERE type = 'index' AND name = 'idx_bug_hunter_findings_dismissed'",
                [],
                |row| row.get(0),
            )
            .expect("sqlite_master");
        assert_eq!(count, 1);
    }

    #[test]
    fn bug_hunter_setup_is_idempotent_and_pins_the_bug_role() {
        let conn = test_crew_conn();
        let route = PersonaRoute {
            provider: "openai".to_string(),
            model: "gpt-5.6-sol".to_string(),
        };
        let first = ensure_bug_hunter_setup_conn(&conn, "/repo", Some(route.clone()), 1_000)
            .expect("first");
        assert!(first.created_bot);
        assert!(first.created_room);
        assert_eq!(first.bot_name, BUG_HUNTER_BOT_NAME);
        assert_eq!(first.room_title, BUG_HUNTER_BOT_NAME);

        let second =
            ensure_bug_hunter_setup_conn(&conn, "/repo", Some(route), 2_000).expect("second");
        assert!(!second.created_bot);
        assert!(!second.created_room);
        assert_eq!(second.bot_id, first.bot_id);
        assert_eq!(second.room_id, first.room_id);

        let bot = crate::agent::bots::find_bot_optional_conn(&conn, "bug hunter")
            .expect("find")
            .expect("bot exists");
        assert_eq!(bot.id, first.bot_id);
        assert!(bot.enabled);
        assert_eq!(bot.provider.as_deref(), Some("openai"));
        assert_eq!(bot.model.as_deref(), Some("gpt-5.6-sol"));
        assert!(bot.persona.contains(BUG_HUNTER_SKILL));

        let bots: i64 = conn
            .query_row("SELECT COUNT(*) FROM haru_bots", [], |row| row.get(0))
            .expect("bot count");
        assert_eq!(bots, 1);
        let rooms: i64 = conn
            .query_row("SELECT COUNT(*) FROM crew_rooms", [], |row| row.get(0))
            .expect("room count");
        assert_eq!(rooms, 1);
        let members =
            crate::agent::crew_rooms::room_members_conn(&conn, &first.room_id).expect("members");
        assert!(members.iter().any(|member| member.bot_id == first.bot_id));
    }

    #[test]
    fn bug_hunter_setup_repairs_a_partial_existing_setup() {
        let conn = test_crew_conn();
        let bot = crate::agent::bots::create_bot_conn(&conn, bot_input("bug hunter", "/repo"), 10)
            .expect("seed bot");
        crate::agent::bots::update_bot_conn(
            &conn,
            &bot.id,
            BotPatch {
                enabled: Some(false),
                ..Default::default()
            },
            20,
        )
        .expect("disable bot");

        let setup = ensure_bug_hunter_setup_conn(&conn, "/repo", None, 30).expect("repair");
        assert!(!setup.created_bot);
        assert!(setup.created_room);
        assert_eq!(setup.bot_id, bot.id);
        let repaired = crate::agent::bots::find_bot_optional_conn(&conn, "Bug Hunter")
            .expect("find")
            .expect("bot exists");
        // An explicit disabled state is respected; setup repairs the identity
        // and room without silently turning the detector back on.
        assert!(!repaired.enabled);
        assert_eq!(repaired.dir, "/repo");
        assert!(repaired.persona.contains(BUG_HUNTER_SKILL));
        // No role configured: no provider pin is invented.
        assert!(repaired.provider.is_none());
        assert!(repaired.model.is_none());

        let again = ensure_bug_hunter_setup_conn(&conn, "/repo", None, 40).expect("second");
        assert!(!again.created_bot);
        assert!(!again.created_room);
        assert_eq!(again.room_id, setup.room_id);
    }

    #[test]
    fn seed_crew_member_is_idempotent_and_preserves_toggle() {
        let conn = test_crew_conn();
        let first = seed_crew_member_conn(&conn, "/repo", None, 10).expect("seed");
        assert_eq!(first.name, BUG_HUNTER_BOT_NAME);
        assert_eq!(first.kind, BUG_HUNTER_BOT_KIND);
        assert!(first.enabled);

        let disabled = set_enabled_conn(&conn, "/repo", None, false, 20).expect("disable");
        assert!(!disabled.enabled);
        assert!(!is_enabled());

        // Seeding again must not re-enable or duplicate the member.
        let seeded = seed_crew_member_conn(&conn, "/repo", None, 30).expect("seed again");
        assert_eq!(seeded.id, first.id);
        assert!(!seeded.enabled);
        let bots: i64 = conn
            .query_row("SELECT COUNT(*) FROM haru_bots", [], |row| row.get(0))
            .expect("bot count");
        assert_eq!(bots, 1);

        let enabled = set_enabled_conn(&conn, "/repo", None, true, 40).expect("enable");
        assert!(enabled.enabled);
        assert!(is_enabled());
    }

    fn detected(kind: &str, session: &str, severity: &str) -> DetectedFinding {
        DetectedFinding {
            kind: kind.to_string(),
            severity: severity.to_string(),
            session_id: session.to_string(),
            title: format!("{kind} title"),
            detail: format!("{kind} detail"),
            evidence: json!([{ "event": "synthetic" }]),
            event_ts_ms: 1,
        }
    }

    #[test]
    fn compaction_storm_is_detected_with_expected_severity() {
        let mut detector = Detector::new();
        let t0 = 1_000_000u64;

        // Two started + one ended within 120s => 3 events, warning (only 2 starts).
        let mut findings =
            detector.ingest(&evt("session.compaction.started", "s1", t0, 1, json!({})));
        assert!(findings.is_empty());
        findings.extend(detector.ingest(&evt(
            "session.compaction.ended",
            "s1",
            t0 + 10,
            2,
            json!({}),
        )));
        assert!(findings.is_empty());
        findings.extend(detector.ingest(&evt(
            "session.compaction.started",
            "s1",
            t0 + 20,
            3,
            json!({}),
        )));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "compaction_loop");
        assert_eq!(findings[0].severity, "warning");

        // Third start inside the window escalates to critical.
        let findings = detector.ingest(&evt(
            "session.compaction.started",
            "s1",
            t0 + 30,
            4,
            json!({}),
        ));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "compaction_loop");
        assert_eq!(findings[0].severity, "critical");
    }

    #[test]
    fn two_context_truncations_trigger_compaction_loop_warning() {
        let mut detector = Detector::new();
        let t0 = 2_000_000u64;
        let first = detector.ingest(&evt(
            "session.context.truncated",
            "s1",
            t0,
            1,
            json!({ "reason": "window_clamp" }),
        ));
        assert!(first.is_empty());
        let second = detector.ingest(&evt(
            "session.context.truncated",
            "s1",
            t0 + 1_000,
            2,
            json!({ "reason": "window_clamp" }),
        ));
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].kind, "compaction_loop");
        assert_eq!(second[0].severity, "warning");
    }

    #[test]
    fn compaction_events_outside_window_do_not_trigger() {
        let mut detector = Detector::new();
        let t0 = 3_000_000u64;
        detector.ingest(&evt("session.compaction.started", "s1", t0, 1, json!({})));
        detector.ingest(&evt(
            "session.compaction.ended",
            "s1",
            t0 + 1_000,
            2,
            json!({}),
        ));
        let findings = detector.ingest(&evt(
            "session.compaction.started",
            "s1",
            t0 + 120_001,
            3,
            json!({}),
        ));
        assert!(
            findings.is_empty(),
            "stale compaction events must be pruned"
        );
    }

    #[test]
    fn recovery_loop_counts_recovery_kinds_and_loop_is_immediate() {
        let mut detector = Detector::new();
        let t0 = 4_000_000u64;

        assert!(detector
            .ingest(&evt(
                "session.run.recovery",
                "s1",
                t0,
                1,
                json!({ "kind": "truncated" })
            ))
            .is_empty());
        assert!(detector
            .ingest(&evt(
                "session.run.recovery",
                "s1",
                t0 + 100,
                2,
                json!({ "kind": "empty_turn" })
            ))
            .is_empty());
        let findings = detector.ingest(&evt(
            "session.run.recovery",
            "s1",
            t0 + 200,
            3,
            json!({ "kind": "provider" }),
        ));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "recovery_loop");
        assert_eq!(findings[0].severity, "warning");

        // A `loop` recovery is immediately critical even on its own session.
        let loop_findings = detector.ingest(&evt(
            "session.run.recovery",
            "s2",
            t0,
            4,
            json!({ "kind": "loop" }),
        ));
        assert_eq!(loop_findings.len(), 1);
        assert_eq!(loop_findings[0].kind, "recovery_loop");
        assert_eq!(loop_findings[0].severity, "critical");
        assert!(loop_findings[0].title.contains("model loop"));
    }

    #[test]
    fn output_limit_recoveries_emit_distinct_output_limit_finding() {
        let mut detector = Detector::new();
        let t0 = 5_000_000u64;
        let first = detector.ingest(&evt(
            "session.run.recovery",
            "s1",
            t0,
            1,
            json!({ "kind": "output_limit", "max_tokens": 4096 }),
        ));
        assert!(first.is_empty());
        let second = detector.ingest(&evt(
            "session.run.recovery",
            "s1",
            t0 + 500,
            2,
            json!({ "kind": "output_limit", "max_tokens": 2048 }),
        ));
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].kind, "output_limit_loop");
        assert_eq!(second[0].severity, "warning");
    }

    #[test]
    fn recovery_events_with_uncounted_kinds_do_not_trigger() {
        let mut detector = Detector::new();
        let t0 = 6_000_000u64;
        for (i, kind) in ["checking", "goal", "unproductive", "unknown"]
            .iter()
            .enumerate()
        {
            let findings = detector.ingest(&evt(
                "session.run.recovery",
                "s1",
                t0 + i as u64,
                i as u64 + 1,
                json!({ "kind": kind }),
            ));
            assert!(
                findings.is_empty(),
                "kind {kind} must not count toward recovery_loop"
            );
        }
    }

    #[test]
    fn repeated_tool_failures_for_same_tool_trigger_tool_loop() {
        let mut detector = Detector::new();
        let t0 = 7_000_000u64;
        assert!(detector
            .ingest(&evt(
                "session.tool.failed",
                "s1",
                t0,
                1,
                json!({ "name": "view_file", "error": "not found" })
            ))
            .is_empty());
        assert!(detector
            .ingest(&evt(
                "session.tool.failed",
                "s1",
                t0 + 100,
                2,
                json!({ "name": "view_file", "error": "timed out" })
            ))
            .is_empty());
        let findings = detector.ingest(&evt(
            "session.tool.failed",
            "s1",
            t0 + 200,
            3,
            json!({ "name": "view_file", "error": "permission denied" }),
        ));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "tool_loop");
        assert!(findings[0].title.contains("view_file"));
    }

    #[test]
    fn tool_failures_on_different_tools_do_not_trigger() {
        let mut detector = Detector::new();
        let t0 = 8_000_000u64;
        for (i, tool) in ["view_file", "grep", "run_command"].iter().enumerate() {
            let findings = detector.ingest(&evt(
                "session.tool.blocked",
                "s1",
                t0 + i as u64,
                i as u64 + 1,
                json!({ "name": tool, "reason": "plan mode" }),
            ));
            assert!(findings.is_empty());
        }
    }

    #[test]
    fn identical_failed_tool_calls_trigger_even_at_two_occurrences() {
        let mut detector = Detector::new();
        let t0 = 9_000_000u64;
        assert!(detector
            .ingest(&evt(
                "session.tool.failed",
                "s1",
                t0,
                1,
                json!({ "tool": "edit_file", "error": "old_string not found" })
            ))
            .is_empty());
        let findings = detector.ingest(&evt(
            "session.tool.failed",
            "s1",
            t0 + 50,
            2,
            json!({ "tool": "edit_file", "error": "old_string not found" }),
        ));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "tool_loop");
        assert!(findings[0].title.contains("same failure"));
    }

    #[test]
    fn provider_error_storm_triggers_on_repeated_errors() {
        let mut detector = Detector::new();
        let t0 = 10_000_000u64;
        let first = detector.ingest(&evt(
            "session.error",
            "s1",
            t0,
            1,
            json!({ "message": "provider 503" }),
        ));
        assert!(first.is_empty());
        let second = detector.ingest(&evt(
            "session.error",
            "s1",
            t0 + 1_000,
            2,
            json!({ "message": "provider 503" }),
        ));
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].kind, "provider_error_storm");
        assert_eq!(second[0].severity, "warning");
        let third = detector.ingest(&evt(
            "agent-stream:error",
            "s1",
            t0 + 2_000,
            3,
            json!({ "message": "provider 503" }),
        ));
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].kind, "provider_error_storm");
        assert_eq!(third[0].severity, "critical");
    }

    #[test]
    fn provider_errors_outside_sixty_seconds_do_not_storm() {
        let mut detector = Detector::new();
        let t0 = 11_000_000u64;
        detector.ingest(&evt(
            "session.error",
            "s1",
            t0,
            1,
            json!({ "message": "provider 503" }),
        ));
        let findings = detector.ingest(&evt(
            "session.error",
            "s1",
            t0 + 60_001,
            2,
            json!({ "message": "provider 503" }),
        ));
        assert!(findings.is_empty());
    }

    #[test]
    fn terminal_failure_signature_triggers_immediately() {
        let mut detector = Detector::new();
        let t0 = 12_000_000u64;
        let findings = detector.ingest(&evt(
            "agent-stream:error",
            "s1",
            t0,
            1,
            json!({ "message": "Stopped: repeated no-progress action." }),
        ));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "provider_error_storm");
        assert_eq!(findings[0].severity, "critical");
        assert!(findings[0].title.contains("repeated no-progress"));

        let finish_findings = detector.ingest(&evt(
            "session.finish",
            "s2",
            t0,
            2,
            json!({
                "status": "failed",
                "message": "Stopped: the model kept hitting its output token limit."
            }),
        ));
        assert_eq!(finish_findings.len(), 1);
        assert_eq!(finish_findings[0].kind, "provider_error_storm");
        assert_eq!(finish_findings[0].severity, "critical");
    }

    #[test]
    fn successful_finish_and_normal_events_produce_no_findings() {
        let mut detector = Detector::new();
        let t0 = 13_000_000u64;
        let normal_events = [
            ("session.step.started", json!({ "step": 1 })),
            (
                "session.tool.started",
                json!({ "name": "view_file", "input": { "path": "README.md" } }),
            ),
            ("session.tool.success", json!({ "name": "view_file" })),
            (
                "session.step.ended",
                json!({ "finish": "stop", "tokens": 100 }),
            ),
            (
                "session.finish",
                json!({ "explanation": "done", "summary": "done" }),
            ),
            ("agent-stream:text_delta", json!({ "text": "hello" })),
        ];
        for (i, (event, payload)) in normal_events.iter().enumerate() {
            let findings = detector.ingest(&evt(
                event,
                "s1",
                t0 + i as u64,
                i as u64 + 1,
                payload.clone(),
            ));
            assert!(
                findings.is_empty(),
                "normal event {event} must not produce findings"
            );
        }
    }

    #[test]
    fn bug_hunter_events_are_ignored_to_avoid_recursion() {
        let mut detector = Detector::new();
        let t0 = 14_000_000u64;
        let findings = detector.ingest(&evt(
            "bug_hunter.finding",
            "s1",
            t0,
            1,
            json!({ "message": "compaction context empty turn" }),
        ));
        assert!(findings.is_empty());
        let findings = detector.ingest(&evt(
            "bug_hunter.updated",
            "s1",
            t0 + 1,
            2,
            json!({ "count": 1 }),
        ));
        assert!(findings.is_empty());
    }

    #[test]
    fn prune_removes_stale_session_windows() {
        let mut detector = Detector::new();
        let t0 = 15_000_000u64;
        detector.ingest(&evt("session.compaction.started", "s1", t0, 1, json!({})));
        detector.ingest(&evt(
            "session.error",
            "s1",
            t0,
            2,
            json!({ "message": "boom" }),
        ));
        detector.prune(t0 + 121_000);
        assert!(detector.sessions.is_empty());
    }

    #[test]
    fn dedupe_updates_occurrences_within_window_and_creates_new_after_window() {
        let conn = test_conn();
        let t0 = 20_000_000i64;
        let finding = detected("compaction_loop", "s1", "warning");

        let first =
            upsert_finding_on_conn(&conn, &finding, Some("/repo"), t0).expect("first insert");
        assert!(first.created);
        assert_eq!(first.finding.occurrences, 1);
        assert_eq!(first.finding.project_dir.as_deref(), Some("/repo"));

        let mut escalated = finding.clone();
        escalated.severity = "critical".to_string();
        escalated.title = "updated title".to_string();
        let second =
            upsert_finding_on_conn(&conn, &escalated, None, t0 + 1_000).expect("dedupe update");
        assert!(!second.created);
        assert_eq!(second.finding.id, first.finding.id);
        assert_eq!(second.finding.occurrences, 2);
        assert_eq!(second.finding.severity, "critical");
        assert_eq!(second.finding.title, "updated title");
        assert_eq!(second.finding.project_dir.as_deref(), Some("/repo"));
        assert_eq!(second.finding.detected_at_ms, t0);
        assert_eq!(second.finding.updated_at_ms, t0 + 1_000);

        // A different session or kind is a separate finding.
        let other_session = upsert_finding_on_conn(
            &conn,
            &detected("compaction_loop", "s2", "warning"),
            None,
            t0 + 2_000,
        )
        .expect("other session");
        assert!(other_session.created);
        let other_kind = upsert_finding_on_conn(
            &conn,
            &detected("recovery_loop", "s1", "warning"),
            None,
            t0 + 2_000,
        )
        .expect("other kind");
        assert!(other_kind.created);

        // Past the 10-minute dedupe window, a fresh finding row is created.
        let later = upsert_finding_on_conn(&conn, &finding, None, t0 + 10 * 60 * 1000 + 2_000)
            .expect("new row after window");
        assert!(later.created);
        assert_eq!(later.finding.occurrences, 1);
        assert_ne!(later.finding.id, first.finding.id);

        let all = list_findings_on_conn(&conn, false).expect("list");
        assert_eq!(all.len(), 4);
    }

    #[test]
    fn dismissed_findings_are_excluded_by_default_and_can_be_listed() {
        let conn = test_conn();
        let t0 = 30_000_000i64;
        let persisted =
            upsert_finding_on_conn(&conn, &detected("tool_loop", "s1", "warning"), None, t0)
                .expect("insert");
        conn.execute(
            "UPDATE bug_hunter_findings SET dismissed_at_ms = ?1 WHERE id = ?2",
            params![t0 + 5, &persisted.finding.id],
        )
        .expect("dismiss");

        let active = list_findings_on_conn(&conn, false).expect("active list");
        assert!(active.is_empty());
        let all = list_findings_on_conn(&conn, true).expect("all list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].dismissed_at_ms, Some(t0 + 5));

        // A new detection after dismissal creates a new active finding.
        let fresh = upsert_finding_on_conn(
            &conn,
            &detected("tool_loop", "s1", "warning"),
            None,
            t0 + 10,
        )
        .expect("fresh insert");
        assert!(fresh.created);
        assert_ne!(fresh.finding.id, persisted.finding.id);
    }

    #[test]
    fn prune_old_rows_only_deletes_old_dismissed_findings() {
        let conn = test_conn();
        let t0 = 40_000_000i64;
        let active = upsert_finding_on_conn(
            &conn,
            &detected("compaction_loop", "s1", "warning"),
            None,
            t0,
        )
        .expect("active");
        let dismissed =
            upsert_finding_on_conn(&conn, &detected("recovery_loop", "s2", "warning"), None, t0)
                .expect("dismissed");
        conn.execute(
            "UPDATE bug_hunter_findings SET dismissed_at_ms = ?1 WHERE id = ?2",
            params![t0, &dismissed.finding.id],
        )
        .expect("dismiss");
        let deleted = prune_old_rows(&conn, t0 + DISMISSED_RETENTION_MS + 1).expect("prune");
        assert_eq!(deleted, 1);
        let all = list_findings_on_conn(&conn, true).expect("list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, active.finding.id);
    }
}
