//! Host-side telemetry: one writer thread, one guard per agent run, and the
//! Tauri read surface the future dashboard will use.
//!
//! The crate `haru-telemetry` owns the store and the aggregates; this module
//! owns the wiring. Recording is fire-and-forget: the agent loop pushes an event
//! into a bounded channel and never waits on SQLite. A full channel drops the
//! event rather than stalling a run, because telemetry must never be a reason a
//! coding task fails.

use haru_telemetry::{
    classify_model_error, classify_prompt, classify_tool_output, Event, RecentEvent, RunRow, Store,
    Summary, MODEL_ERROR, OUTCOME_CANCELLED, OUTCOME_DONE, OUTCOME_ERROR, OUTCOME_INTERRUPTED,
    OUTCOME_UNVERIFIED, OUTCOME_VERIFIED, PANIC, RUN_END, RUN_START, TOOL_CALL, VANTA_INDEX,
    VERIFY,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, OnceLock};
use std::time::Instant;
use tauri::Manager;

const DB_FILE: &str = "telemetry.sqlite";

struct Recorder {
    tx: mpsc::SyncSender<Event>,
}

static RECORDER: OnceLock<Option<Recorder>> = OnceLock::new();
static RUN_SEQ: AtomicU64 = AtomicU64::new(0);

/// Start the writer thread. Called once from Tauri setup. Failure to open the
/// database disables telemetry for the process and logs; it never blocks start.
pub fn init(app: &tauri::AppHandle) {
    let path = match db_path(app) {
        Some(path) => path,
        None => {
            tracing::warn!(target: "haru_lib::telemetry", "no app data dir; telemetry disabled");
            return;
        }
    };
    let (tx, rx) = mpsc::sync_channel::<Event>(8_192);
    let spawned = std::thread::Builder::new()
        .name("haru-telemetry".to_string())
        .spawn(move || {
            let store = match Store::open(&path) {
                Ok(store) => store,
                Err(error) => {
                    tracing::warn!(
                        target: "haru_lib::telemetry",
                        "cannot open {}: {error}",
                        path.display()
                    );
                    return;
                }
            };
            while let Ok(event) = rx.recv() {
                if let Err(error) = store.record(&event) {
                    tracing::warn!(target: "haru_lib::telemetry", "{error}");
                }
            }
        });
    match spawned {
        Ok(_) => {
            let _ = RECORDER.set(Some(Recorder { tx }));
        }
        Err(error) => tracing::warn!(
            target: "haru_lib::telemetry",
            "writer thread failed: {error}"
        ),
    }
}

pub fn db_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join(DB_FILE))
}

/// Fire-and-forget. Dropping on a full channel is intentional.
pub fn record(event: Event) {
    if let Some(Some(recorder)) = RECORDER.get() {
        let _ = recorder.tx.try_send(event);
    }
}

fn open_store(app: &tauri::AppHandle) -> Result<Store, String> {
    let path = db_path(app).ok_or_else(|| "telemetry: no app data dir".to_string())?;
    Store::open(&path)
}

// -- one run ------------------------------------------------------------------

pub struct RunStart<'a> {
    pub project: &'a str,
    pub thread_id: Option<&'a str>,
    pub session_id: &'a str,
    pub prompt: &'a str,
    pub continuation: bool,
    pub attachments: usize,
    pub max_turns: Option<u32>,
    pub intent: &'a str,
    pub mode: &'a str,
    pub provider: &'a str,
    pub model: &'a str,
}

/// The per-run accumulator. Its `Drop` is the safety net: every exit path that
/// returns before `finish` is recorded as `interrupted`, so a crashed session
/// is visible in the report instead of silently missing.
pub struct TelemetryRun {
    run_id: String,
    project: String,
    thread: String,
    session: String,
    started: Instant,
    model: String,
    provider: String,
    turns: u32,
    tool_calls: u32,
    tool_failures: u32,
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
    verify_cycles: u32,
    verify_state: &'static str,
    files_changed: usize,
    finished: bool,
}

impl TelemetryRun {
    pub fn start(args: RunStart<'_>) -> Self {
        let started = Instant::now();
        let seq = RUN_SEQ.fetch_add(1, Ordering::Relaxed);
        let run_id = format!("{}:{}:{}", args.session_id, haru_telemetry::now_ms(), seq);
        let thread = args
            .thread_id
            .filter(|thread| !thread.is_empty())
            .unwrap_or(args.session_id)
            .to_string();
        let signal = classify_prompt(args.prompt, args.continuation);
        record(
            Event::new(RUN_START)
                .run(run_id.clone())
                .thread(thread.clone())
                .session(args.session_id)
                .project(args.project)
                .model(args.model)
                .provider(args.provider)
                .detail(serde_json::json!({
                    "intent": args.intent,
                    "mode": args.mode,
                    "continuation": args.continuation,
                    "corrective": signal.corrective,
                    "signals": signal.signals,
                    "bucket": signal.bucket,
                    "attachments": args.attachments,
                    "max_turns": args.max_turns,
                })),
        );
        Self {
            run_id,
            project: args.project.to_string(),
            thread,
            session: args.session_id.to_string(),
            started,
            model: args.model.to_string(),
            provider: args.provider.to_string(),
            turns: 0,
            tool_calls: 0,
            tool_failures: 0,
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            verify_cycles: 0,
            verify_state: "not_needed",
            files_changed: 0,
            finished: false,
        }
    }

    /// One completed model turn. Usage is copied as numbers only.
    pub fn turn(&mut self, usage: Option<&crate::swarm::llm::UsagePayload>) {
        self.turns += 1;
        if let Some(usage) = usage {
            self.input_tokens = self.input_tokens.saturating_add(usage.prompt_tokens);
            self.output_tokens = self.output_tokens.saturating_add(usage.completion_tokens);
            self.cached_tokens = self.cached_tokens.saturating_add(usage.cached_tokens);
        }
    }

    /// One executed tool call. `arguments` is read for the Vanta op only; it is
    /// never stored. `output` is read for success/error shape only.
    pub fn tool(
        &mut self,
        name: &str,
        arguments: &serde_json::Value,
        duration_ms: i64,
        output: &str,
        outcome: crate::swarm::tools::ToolOutcome,
    ) {
        // The typed outcome is authoritative. A partial Code Mode run may have
        // changed files and then failed, and its output need not begin with
        // "Tool error:", so the text classifier alone would record an ok.
        let failed = outcome.is_error();
        let error_kind = if failed {
            classify_tool_output(output).or(Some(
                if outcome == crate::swarm::tools::ToolOutcome::Partial {
                    "partial"
                } else {
                    "tool_error"
                },
            ))
        } else {
            None
        };
        let display = tool_display_name(name, arguments);
        self.tool_calls += 1;
        if failed {
            self.tool_failures += 1;
        }
        let mut event = Event::new(TOOL_CALL)
            .run(self.run_id.clone())
            .thread(self.thread.clone())
            .session(self.session.clone())
            .project(self.project.clone())
            .name(display)
            .status(if failed { "error" } else { "ok" })
            .duration_ms(duration_ms);
        if let Some(kind) = error_kind {
            event = event.error_kind(kind);
        }
        record(event);
    }

    /// The programmatic gate ran. `failures` is the loop's running count of
    /// failed cycles, so a recovered run reports the detour it took.
    pub fn verification(&mut self, passed: bool, failures: u32, duration_ms: i64) {
        self.verify_cycles = failures;
        self.verify_state = if passed { "passed" } else { "failed" };
        let mut event = Event::new(VERIFY)
            .run(self.run_id.clone())
            .thread(self.thread.clone())
            .session(self.session.clone())
            .project(self.project.clone())
            .name("programmatic_gate")
            .status(if passed { "ok" } else { "error" })
            .duration_ms(duration_ms)
            .detail(serde_json::json!({ "failures": failures, "passed": passed }));
        if !passed {
            event = event.error_kind("verify_failed");
        }
        record(event);
    }

    pub fn model_error(&self, message: &str) {
        record(
            Event::new(MODEL_ERROR)
                .run(self.run_id.clone())
                .thread(self.thread.clone())
                .session(self.session.clone())
                .project(self.project.clone())
                .name("provider_call")
                .status("error")
                .model(self.model.clone())
                .provider(self.provider.clone())
                .error_kind(classify_model_error(message)),
        );
    }

    /// Settle the run. `files_changed` is a count, never a list.
    pub fn finish(mut self, outcome: &str, files_changed: usize) {
        self.finished = true;
        self.files_changed = files_changed;
        self.emit_end(outcome);
    }

    /// The outcome this run would report right now: no edits is `done`,
    /// edits plus a green gate is `verified`, edits without one is
    /// `unverified`.
    pub fn outcome(&self, files_changed: usize) -> &'static str {
        outcome_for(files_changed, self.verify_state)
    }

    fn emit_end(&self, outcome: &str) {
        record(
            Event::new(RUN_END)
                .run(self.run_id.clone())
                .thread(self.thread.clone())
                .session(self.session.clone())
                .project(self.project.clone())
                .status(outcome)
                .model(self.model.clone())
                .provider(self.provider.clone())
                .duration_ms(self.started.elapsed().as_millis() as i64)
                .tokens(
                    self.input_tokens as i64,
                    self.output_tokens as i64,
                    self.cached_tokens as i64,
                )
                .run_counts(self.turns as i64, self.tool_calls as i64)
                .detail(serde_json::json!({
                    "files_changed": self.files_changed,
                    "verify_cycles": self.verify_cycles,
                    "verify_state": self.verify_state,
                    "tool_failures": self.tool_failures,
                })),
        );
    }
}

impl Drop for TelemetryRun {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.emit_end(OUTCOME_INTERRUPTED);
    }
}

/// A panic is a harness defect. The message and source location can contain
/// user content, so only the fact is recorded.
pub fn record_panic() {
    record(
        Event::new(PANIC)
            .name("panic")
            .status("error")
            .error_kind("panic"),
    );
}

/// `vanta` is recorded by op (`vanta.search`, `vanta.graph_notes`, ...) so the
/// Vanta half of the loop is visible without a second event kind. Everything
/// else keeps its tool name; nothing from `arguments` is copied.
fn tool_display_name(name: &str, arguments: &serde_json::Value) -> String {
    if name != "vanta" {
        return name.chars().take(64).collect();
    }
    let op = arguments
        .get("op")
        .and_then(|value| value.as_str())
        .map(|op| {
            op.chars()
                .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .take(20)
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .filter(|op| !op.is_empty())
        .unwrap_or_else(|| "status".to_string());
    format!("vanta.{op}")
}

// -- Vanta index --------------------------------------------------------------

/// One reindex pass. Counting happens here rather than at the command so the
/// automatic passes (session start, background worker) are measured too.
pub fn record_vanta_index(
    project: &str,
    result: &Result<crate::vanta::ingest::IngestReport, String>,
    duration_ms: i64,
) {
    let mut event = Event::new(VANTA_INDEX)
        .project(project)
        .duration_ms(duration_ms);
    match result {
        Ok(report) => {
            event = event.status("ok").detail(serde_json::json!({
                "files_considered": report.files_considered,
                "files_indexed": report.files_indexed,
                "symbols": report.symbols,
                "edges": report.edges,
                "unresolved": report.unresolved,
                "skipped_unchanged": report.skipped_unchanged,
                "skipped_unsupported": report.skipped_unsupported,
                "skipped_unreadable": report.skipped_unreadable,
                "skipped_oversized": report.skipped_oversized,
            }));
        }
        Err(_) => {
            event = event.status("error").error_kind("vanta_ingest");
        }
    }
    record(event);
}

/// Whether a finished run counts as verified. `files_changed == 0` means there
/// was nothing to check; a gate that never ran is `unverified`, not a success.
pub fn outcome_for(files_changed: usize, verify_state: &str) -> &'static str {
    if files_changed == 0 {
        OUTCOME_DONE
    } else if verify_state == "passed" {
        OUTCOME_VERIFIED
    } else {
        OUTCOME_UNVERIFIED
    }
}

// -- Tauri commands -----------------------------------------------------------

#[tauri::command]
pub fn telemetry_status(app_handle: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let store = open_store(&app_handle)?;
    let status = store.status()?;
    Ok(serde_json::json!({
        "enabled": status.enabled,
        "events": status.events,
        "first_ms": status.first_ms,
        "last_ms": status.last_ms,
        "schema_version": status.schema_version,
        "db": db_path(&app_handle).map(|path| path.display().to_string()),
    }))
}

#[tauri::command]
pub fn telemetry_summary(
    app_handle: tauri::AppHandle,
    days: Option<u32>,
    project: Option<String>,
) -> Result<Summary, String> {
    let store = open_store(&app_handle)?;
    store.summary(
        haru_telemetry::days_ago_ms(days.unwrap_or(7)),
        project.as_deref(),
    )
}

#[tauri::command]
pub fn telemetry_runs(
    app_handle: tauri::AppHandle,
    days: Option<u32>,
    project: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<RunRow>, String> {
    let store = open_store(&app_handle)?;
    store.runs(
        haru_telemetry::days_ago_ms(days.unwrap_or(7)),
        project.as_deref(),
        limit.unwrap_or(50),
    )
}

#[tauri::command]
pub fn telemetry_events(
    app_handle: tauri::AppHandle,
    limit: Option<usize>,
    kind: Option<String>,
) -> Result<Vec<RecentEvent>, String> {
    let store = open_store(&app_handle)?;
    store.recent(limit.unwrap_or(100), kind.as_deref())
}

#[tauri::command]
pub fn telemetry_set_enabled(app_handle: tauri::AppHandle, enabled: bool) -> Result<bool, String> {
    let store = open_store(&app_handle)?;
    store.set_enabled(enabled)?;
    Ok(store.enabled())
}

#[tauri::command]
pub fn telemetry_clear(app_handle: tauri::AppHandle) -> Result<usize, String> {
    let store = open_store(&app_handle)?;
    store.clear()
}

/// The chat check-in: one anonymous boolean. `project`, `thread` and `session`
/// are hashed by the store; no text from the conversation is read.
#[tauri::command]
pub fn telemetry_feedback(
    value: String,
    project: Option<String>,
    thread_id: Option<String>,
    session_id: Option<String>,
) -> Result<(), String> {
    let value = value.trim().to_ascii_lowercase();
    if value != "yes" && value != "no" {
        return Err("telemetry_feedback expects yes or no".to_string());
    }
    let mut event = Event::new(haru_telemetry::FEEDBACK)
        .name("check_in")
        .status(value);
    if let Some(project) = project.filter(|value| !value.trim().is_empty()) {
        event = event.project(project);
    }
    if let Some(thread) = thread_id.filter(|value| !value.trim().is_empty()) {
        event = event.thread(thread);
    }
    if let Some(session) = session_id.filter(|value| !value.trim().is_empty()) {
        event = event.session(session);
    }
    record(event);
    Ok(())
}

// Keep the outcome constants referenced here so the closed vocabulary stays in
// one place even when only some are used by this module's own helpers.
#[allow(dead_code)]
const OUTCOMES: [&str; 6] = [
    OUTCOME_DONE,
    OUTCOME_VERIFIED,
    OUTCOME_UNVERIFIED,
    OUTCOME_ERROR,
    OUTCOME_CANCELLED,
    OUTCOME_INTERRUPTED,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_requires_a_green_gate_after_edits() {
        assert_eq!(outcome_for(0, "not_needed"), OUTCOME_DONE);
        assert_eq!(outcome_for(2, "passed"), OUTCOME_VERIFIED);
        assert_eq!(outcome_for(2, "failed"), OUTCOME_UNVERIFIED);
        assert_eq!(outcome_for(2, "not_needed"), OUTCOME_UNVERIFIED);
    }

    #[test]
    fn vanta_calls_are_named_by_op_and_other_tools_are_not() {
        assert_eq!(
            tool_display_name("vanta", &serde_json::json!({ "op": "graph_notes" })),
            "vanta.graph_notes"
        );
        assert_eq!(
            tool_display_name("vanta", &serde_json::json!({ "op": "search" })),
            "vanta.search"
        );
        assert_eq!(
            tool_display_name("vanta", &serde_json::json!({})),
            "vanta.status"
        );
        assert_eq!(
            tool_display_name("read_file", &serde_json::json!({ "path": "C:/secret.txt" })),
            "read_file"
        );
    }
}
