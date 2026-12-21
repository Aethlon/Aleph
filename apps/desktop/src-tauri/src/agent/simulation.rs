//! Speculative execution ("simulation") engine for Aleph Code.
//!
//! When a request is complex, failing, multi-file, architectural or uncertain,
//! it can be cheaper to try a few distinct approaches in parallel than to
//! commit to the first one. This module:
//!
//! 1. Gates speculation with a pure cost/benefit heuristic so trivial one-line
//!    edits never spawn extra worktrees or model sessions.
//! 2. Proposes deterministic, distinct candidate approaches.
//! 3. Creates one isolated git worktree + harness session per candidate via the
//!    existing worktree and harness APIs (never duplicating their logic).
//! 4. Persists runs, candidates and bounded event history in additive global-DB
//!    tables, and monitors sessions in a background task until they settle.
//! 5. Auto-selects a winner correctness-first (completed, tests passing,
//!    verification evidence, then shorter duration) without merging or deleting
//!    any user work.
//!
//! Selection never merges a branch automatically. Worktrees are only removed
//! by the explicit `simulation_prune` command, and the selected candidate is
//! always preserved.

use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::AppHandle;

const MAX_CANDIDATES: usize = 4;
const MIN_CANDIDATES: usize = 2;
const MAX_RETAINED_RUNS: usize = 100;
const MAX_EVENTS_PER_RUN: usize = 250;
const MAX_RESULT_CHARS: usize = 8_000;
const MAX_EVIDENCE_CHARS: usize = 8_000;
const MAX_ERROR_CHARS: usize = 2_000;
const MAX_EVENT_DETAIL_CHARS: usize = 4_000;
const MAX_LABEL_CHARS: usize = 64;
const MAX_APPROACH_CHARS: usize = 4_000;

const DEFAULT_TIMEOUT_MS: i64 = 30 * 60 * 1_000;
const MIN_TIMEOUT_MS: i64 = 60 * 1_000;
const MAX_TIMEOUT_MS: i64 = 2 * 60 * 60 * 1_000;
const MONITOR_POLL: Duration = Duration::from_millis(1_000);

const SELECTION_POLICY: &str = "correctness_first";

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SimulationGate {
    pub allowed: bool,
    /// True when an explicit simulation request in the prompt is what allowed
    /// the run (or would have, if the candidate count were valid).
    pub forced: bool,
    pub recommended: bool,
    pub candidate_count: usize,
    pub complexity_score: u32,
    pub signals: Vec<String>,
    pub reason: String,
    pub cost_note: String,
    pub estimated_cost_multiplier: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimulationApproach {
    pub label: String,
    pub approach: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SimulationPlan {
    pub gate: SimulationGate,
    /// True when the gate allows speculation or the caller forced it.
    pub recommended: bool,
    pub forced: bool,
    pub candidate_count: usize,
    pub approaches: Vec<SimulationApproach>,
    pub selection_policy: String,
    pub cost_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimulationCandidateInput {
    pub label: String,
    #[serde(default)]
    pub approach: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationStartInput {
    pub project_dir: String,
    pub prompt: String,
    #[serde(default)]
    pub candidate_count: Option<usize>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub force: Option<bool>,
    #[serde(default)]
    pub candidates: Option<Vec<SimulationCandidateInput>>,
    /// Optional per-candidate wall-clock timeout in milliseconds (clamped).
    #[serde(default)]
    pub timeout_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimulationRun {
    pub id: String,
    pub project_dir: String,
    pub base_branch: String,
    pub prompt: String,
    pub status: String,
    pub max_candidates: usize,
    pub selection_policy: String,
    pub selected_candidate_id: Option<String>,
    pub reason: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub ended_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimulationCandidate {
    pub id: String,
    pub run_id: String,
    pub label: String,
    pub approach: String,
    pub worktree_dir: Option<String>,
    pub branch: Option<String>,
    pub session_id: Option<String>,
    pub thread_id: Option<String>,
    pub status: String,
    pub result: Option<String>,
    pub evidence: Option<String>,
    pub error: Option<String>,
    pub files_changed: i64,
    pub tests_passed: i64,
    pub tests_failed: i64,
    pub duration_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimulationEvent {
    pub id: String,
    pub run_id: String,
    pub candidate_id: Option<String>,
    pub kind: String,
    pub detail_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimulationRunDetail {
    pub run: SimulationRun,
    pub candidates: Vec<SimulationCandidate>,
    pub events: Vec<SimulationEvent>,
}

/// One candidate that `plan_cancellation` will cancel. Kept pure so status
/// transitions can be tested without touching git, sessions or SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateCancellation {
    pub id: String,
    pub session_id: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CancellationPlan {
    pub candidate_updates: Vec<CandidateCancellation>,
    pub abort_session_ids: Vec<String>,
}

// ---------------------------------------------------------------------------
// Pure gate + approach planning
// ---------------------------------------------------------------------------

fn has_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| lower.contains(needle))
}

fn explicit_force_in_prompt(lower: &str) -> bool {
    has_any(
        lower,
        &[
            "simulate",
            "simulation",
            "speculative",
            "try multiple approaches",
            "parallel approaches",
            "force simulation",
            "force simulate",
            "/simulate",
        ],
    )
}

fn is_trivial_cue(lower: &str) -> bool {
    has_any(
        lower,
        &[
            "typo",
            "one-line",
            "one line",
            "single-line",
            "single line",
            "add a comment",
            "add comment",
            "formatting",
            "format code",
            "whitespace",
            "bump version",
            "rename variable",
            "change label",
            "change text",
            "update readme",
            "log message",
            "console.log",
            "error message",
            "docs only",
            "documentation only",
        ],
    )
}

/// Pure cost/benefit heuristic. Speculation is only allowed with at least two
/// candidates and either an explicit simulation request in the prompt or
/// meaningful complexity/failure/multi-file/architectural/uncertainty signals.
/// Trivial one-line edits are rejected unless explicitly forced.
pub fn should_simulate(prompt: &str, candidate_count: usize, project_dir: &str) -> SimulationGate {
    let text = prompt.trim();
    let project = project_dir.trim();
    let lower = text.to_lowercase();
    let word_count = lower.split_whitespace().count();
    let non_empty_lines = text.lines().filter(|line| !line.trim().is_empty()).count();

    let failing = has_any(
        &lower,
        &[
            "failing",
            "fails",
            "failure",
            "broken",
            "crash",
            "crashes",
            "panic",
            "regression",
            "flaky",
            "bug",
            "debug",
            "diagnose",
            "not working",
        ],
    );
    let multi_file = has_any(
        &lower,
        &[
            "multi-file",
            "multi file",
            "multiple files",
            "several files",
            "across files",
            "across the codebase",
            "all files",
            "refactor",
            "migrate",
            "migration",
            "restructure",
            "rename across",
            "rename all",
            "extract module",
            "split module",
            "move files",
        ],
    );
    let architectural = has_any(
        &lower,
        &[
            "architecture",
            "architectural",
            "redesign",
            "rewrite",
            "pipeline",
            "protocol",
            "schema",
            "engine",
            "framework",
            "distributed",
            "concurrency",
            "concurrent",
            "end-to-end",
            "integration",
            "state machine",
            "runtime",
            "database",
        ],
    );
    let uncertain = has_any(
        &lower,
        &[
            "uncertain",
            "unclear",
            "investigate",
            "explore",
            "tradeoff",
            "trade-off",
            "alternatives",
            "alternative",
            "not sure",
            "unknown",
            "compare approaches",
            "multiple approaches",
            "decide between",
            "design decision",
            "root cause",
        ],
    );
    let verification = has_any(
        &lower,
        &[
            "test",
            "tests",
            "testing",
            "verify",
            "verification",
            "benchmark",
            "checks",
        ],
    );

    let mut signals: Vec<String> = Vec::new();
    let mut score: u32 = 0;
    if failing {
        score += 2;
        signals.push("failing or buggy behavior".to_string());
    }
    if multi_file {
        score += 2;
        signals.push("multi-file or refactor scope".to_string());
    }
    if architectural {
        score += 2;
        signals.push("architectural or structural change".to_string());
    }
    if uncertain {
        score += 2;
        signals.push("uncertainty or investigation needed".to_string());
    }
    if verification {
        score += 1;
        signals.push("verification-sensitive".to_string());
    }
    if word_count >= 24 || non_empty_lines >= 3 {
        score += 1;
        signals.push("broad or multi-step request".to_string());
    }
    let trivial = is_trivial_cue(&lower);
    if trivial {
        score = score.saturating_sub(3);
        signals.push("simple-edit cue".to_string());
    }

    let explicit_force = explicit_force_in_prompt(&lower);
    let count_ok = (MIN_CANDIDATES..=MAX_CANDIDATES).contains(&candidate_count);
    let cost_note = format!(
        "Speculative execution runs {} isolated worktree sessions in parallel, roughly {}x the tokens and compute of one run plus extra worktrees on disk; it pays off only when alternative solutions reduce correctness risk, not for trivial edits.",
        candidate_count, candidate_count
    );

    if text.is_empty() {
        return SimulationGate {
            allowed: false,
            forced: false,
            recommended: false,
            candidate_count,
            complexity_score: 0,
            signals,
            reason: "A prompt is required before considering speculative execution.".to_string(),
            cost_note,
            estimated_cost_multiplier: candidate_count as f64,
        };
    }
    if project.is_empty() {
        return SimulationGate {
            allowed: false,
            forced: false,
            recommended: false,
            candidate_count,
            complexity_score: score,
            signals,
            reason: "A project directory is required for speculative execution.".to_string(),
            cost_note,
            estimated_cost_multiplier: candidate_count as f64,
        };
    }
    if !count_ok {
        return SimulationGate {
            allowed: false,
            forced: false,
            recommended: false,
            candidate_count,
            complexity_score: score,
            signals,
            reason: format!(
                "Speculative execution needs between {} and {} candidates (got {}).",
                MIN_CANDIDATES, MAX_CANDIDATES, candidate_count
            ),
            cost_note,
            estimated_cost_multiplier: candidate_count as f64,
        };
    }

    let (allowed, forced, reason) = if explicit_force {
        (
            true,
            true,
            "Explicit simulation request detected in the prompt; speculative candidates are enabled.".to_string(),
        )
    } else if trivial && score < 4 {
        (
            false,
            false,
            "This looks like a simple one-line or mechanical edit; speculative worktrees would multiply cost without meaningful benefit.".to_string(),
        )
    } else if score >= 2 {
        (
            true,
            false,
            format!(
                "Complex or uncertain work detected ({}); parallel candidates are likely to reduce rework risk.",
                signals.join(", ")
            ),
        )
    } else {
        (
            false,
            false,
            "The prompt does not show enough complexity, failure, multi-file, architectural or uncertainty signals to justify speculative execution.".to_string(),
        )
    };

    SimulationGate {
        allowed,
        forced,
        recommended: allowed,
        candidate_count,
        complexity_score: score,
        signals,
        reason,
        cost_note,
        estimated_cost_multiplier: candidate_count as f64,
    }
}

fn approach_instructions(label: &str) -> &'static str {
    match label {
        "minimal-change" => {
            "Make the smallest correct change that satisfies the request. Avoid unrelated refactors, preserve existing behavior and public interfaces, and keep the diff easy to review."
        }
        "verify-first" => {
            "Start by reproducing the failure or identifying the exact checks that prove the requested behavior. Confirm the failing baseline, make the targeted fix, then re-run the relevant tests and report exact pass/fail counts."
        }
        "investigate-first" => {
            "Before editing, trace the relevant code paths, callers and root cause. State the hypothesis and constraints, choose the least invasive fix that addresses the cause, then verify with tests and report the evidence."
        }
        "alternative-architecture" => {
            "Design a clean alternative implementation that improves structure or removes the underlying fragility while preserving behavior. Explain the design choice, implement it in cohesive steps, and verify with the repository's tests or checks."
        }
        _ => {
            "Implement the requested change carefully in this isolated worktree, verify with the repository's relevant tests or checks, and report concrete evidence of what changed and what passed."
        }
    }
}

const APPROACH_LABELS: &[&str] = &[
    "minimal-change",
    "verify-first",
    "investigate-first",
    "alternative-architecture",
];

/// Deterministic, distinct approaches (bounded to 2..=4). The ordering is
/// tailored to prompt signals so failing work gets verify-first first and
/// structural work gets alternative-architecture first, while remaining fully
/// deterministic for the same prompt and count.
pub fn propose_approaches(prompt: &str, count: usize) -> Vec<SimulationApproach> {
    let count = count.clamp(MIN_CANDIDATES, MAX_CANDIDATES);
    let lower = prompt.to_lowercase();
    let failing = has_any(
        &lower,
        &[
            "failing",
            "fails",
            "failure",
            "broken",
            "crash",
            "regression",
            "flaky",
            "bug",
        ],
    );
    let architectural = has_any(
        &lower,
        &[
            "architecture",
            "architectural",
            "refactor",
            "rewrite",
            "redesign",
            "pipeline",
            "protocol",
            "schema",
            "engine",
            "multi-file",
            "multiple files",
        ],
    );
    let investigate = has_any(
        &lower,
        &[
            "uncertain",
            "unclear",
            "investigate",
            "explore",
            "tradeoff",
            "trade-off",
            "not sure",
            "unknown",
            "root cause",
            "alternatives",
        ],
    );

    let mut order: Vec<&'static str> = Vec::with_capacity(APPROACH_LABELS.len());
    if failing {
        order.push("verify-first");
    }
    if architectural {
        order.push("alternative-architecture");
    }
    if investigate {
        order.push("investigate-first");
    }
    for label in APPROACH_LABELS {
        if !order.contains(label) {
            order.push(label);
        }
    }
    order.truncate(count);
    order
        .into_iter()
        .map(|label| SimulationApproach {
            label: label.to_string(),
            approach: approach_instructions(label).to_string(),
        })
        .collect()
}

fn normalize_approaches(
    prompt: &str,
    candidate_count: usize,
    custom: Vec<SimulationCandidateInput>,
) -> Result<Vec<SimulationApproach>, String> {
    if custom.is_empty() {
        if !(MIN_CANDIDATES..=MAX_CANDIDATES).contains(&candidate_count) {
            return Err(format!(
                "candidate_count must be between {} and {}",
                MIN_CANDIDATES, MAX_CANDIDATES
            ));
        }
        return Ok(propose_approaches(prompt, candidate_count));
    }
    if !(MIN_CANDIDATES..=MAX_CANDIDATES).contains(&custom.len()) {
        return Err(format!(
            "simulation needs between {} and {} candidates (got {})",
            MIN_CANDIDATES,
            MAX_CANDIDATES,
            custom.len()
        ));
    }
    let mut out: Vec<SimulationApproach> = Vec::with_capacity(custom.len());
    for (index, item) in custom.into_iter().enumerate() {
        let mut label = item.label.trim().to_string();
        if label.is_empty() {
            label = format!("candidate-{}", index + 1);
        }
        if label.chars().count() > MAX_LABEL_CHARS {
            label = label.chars().take(MAX_LABEL_CHARS).collect();
        }
        let base = label.clone();
        let mut suffix = 2;
        while out.iter().any(|a| a.label.eq_ignore_ascii_case(&label)) {
            label = format!("{base}-{suffix}");
            suffix += 1;
        }
        let mut approach = item.approach.trim().to_string();
        if approach.is_empty() {
            approach = approach_instructions(&label).to_string();
        }
        if approach.chars().count() > MAX_APPROACH_CHARS {
            approach = truncate_text(&approach, MAX_APPROACH_CHARS);
        }
        out.push(SimulationApproach { label, approach });
    }
    Ok(out)
}

fn build_candidate_prompt(original: &str, label: &str, approach: &str) -> String {
    format!(
        "{original}\n\n## Simulation candidate: {label}\nYou are one of several isolated speculative candidates, each working in its own git worktree. Do not touch the main checkout or another candidate's worktree.\n\nApproach instructions:\n{approach}\n\nVerification and reporting requirements:\n- Implement the requested change using this approach.\n- Verify with the repository's relevant tests or checks.\n- In your final summary, report files changed, the exact test/check commands run, pass/fail counts, and concrete evidence that the change works.\n"
    )
}

// ---------------------------------------------------------------------------
// Pure selection + cancellation helpers
// ---------------------------------------------------------------------------

/// Correctness-first winner selection. Only completed candidates are eligible.
/// Ranking: tests_passed > tests_failed first, then verification evidence
/// present, then shorter duration, then original order (stable tie-break).
pub fn select_best_candidate(candidates: &[SimulationCandidate]) -> Option<String> {
    let key = |candidate: &SimulationCandidate, index: usize| {
        let tests_green = candidate.tests_passed > candidate.tests_failed;
        let has_evidence = candidate
            .evidence
            .as_deref()
            .is_some_and(|evidence| !evidence.trim().is_empty());
        (
            !tests_green,
            !has_evidence,
            candidate.duration_ms.max(0),
            index,
        )
    };
    candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| candidate.status == "completed")
        .min_by_key(|(index, candidate)| key(candidate, *index))
        .map(|(_, candidate)| candidate.id.clone())
}

/// Pure cancellation plan: active candidates become cancelled, and only live
/// sessions belonging to those active candidates are asked to abort.
pub fn plan_cancellation(candidates: &[SimulationCandidate]) -> CancellationPlan {
    let mut plan = CancellationPlan::default();
    for candidate in candidates {
        if !matches!(candidate.status.as_str(), "queued" | "running") {
            continue;
        }
        if let Some(session_id) = candidate
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if !plan.abort_session_ids.iter().any(|id| id == session_id) {
                plan.abort_session_ids.push(session_id.to_string());
            }
        }
        plan.candidate_updates.push(CandidateCancellation {
            id: candidate.id.clone(),
            session_id: candidate.session_id.clone(),
            created_at_ms: candidate.created_at_ms,
        });
    }
    plan
}

pub fn is_terminal_run_status(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}

fn map_session_terminal(status: &str) -> Option<&'static str> {
    match status.trim().to_ascii_lowercase().as_str() {
        "completed" | "complete" | "succeeded" | "success" => Some("completed"),
        "failed" | "error" | "exhausted" | "interrupted" | "timeout" | "timed_out" => {
            Some("failed")
        }
        "aborted" | "stopped" | "cancelled" | "canceled" => Some("cancelled"),
        _ => None,
    }
}

/// Extract (passed, failed) test counts from an agent summary / verification
/// report. Falls back to qualitative phrases when no numbers are present.
pub fn parse_test_counts(text: &str) -> (i64, i64) {
    if text.trim().is_empty() {
        return (0, 0);
    }
    fn max_capture(text: &str, pattern: &str) -> i64 {
        let Ok(re) = regex::Regex::new(pattern) else {
            return 0;
        };
        re.captures_iter(text)
            .filter_map(|cap| cap.get(1).and_then(|m| m.as_str().parse::<i64>().ok()))
            .max()
            .unwrap_or(0)
            .max(0)
    }
    let mut passed = max_capture(text, r"(?i)(\d+)\s+(?:tests?\s+)?passed");
    passed = passed.max(max_capture(text, r"(?i)passed\s*[:=]\s*(\d+)"));
    let mut failed = max_capture(text, r"(?i)(\d+)\s+(?:tests?\s+)?failed");
    failed = failed.max(max_capture(text, r"(?i)failed\s*[:=]\s*(\d+)"));

    if passed == 0 && failed == 0 {
        let lower = text.to_ascii_lowercase();
        let negative = [
            "tests fail",
            "tests failed",
            "test failed",
            "failing test",
            "verification failed",
            "checks failed",
        ];
        let positive = [
            "all tests pass",
            "tests pass",
            "test suite passes",
            "checks pass",
            "checks passed",
            "verification passed",
            "verified with",
            "tests are green",
        ];
        if negative.iter().any(|phrase| lower.contains(phrase)) {
            failed = 1;
        } else if positive.iter().any(|phrase| lower.contains(phrase)) {
            passed = 1;
        }
    }
    (passed, failed)
}

// ---------------------------------------------------------------------------
// Bounded text helpers
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn truncate_text(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        raw.to_string()
    } else {
        raw.chars().take(max_chars).collect()
    }
}

fn bounded_json(value: &serde_json::Value, max_chars: usize) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    if raw.chars().count() <= max_chars {
        raw
    } else {
        let preview = truncate_text(&raw, max_chars.saturating_sub(80));
        json!({ "truncated": true, "preview": preview }).to_string()
    }
}

// ---------------------------------------------------------------------------
// Additive global DB schema + CRUD (Connection-based so tests can use SQLite)
// ---------------------------------------------------------------------------

fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS simulation_runs (
           id TEXT PRIMARY KEY,
           project_dir TEXT NOT NULL,
           base_branch TEXT NOT NULL DEFAULT '',
           prompt TEXT NOT NULL,
           status TEXT NOT NULL,
           max_candidates INTEGER NOT NULL DEFAULT 2,
           selection_policy TEXT NOT NULL DEFAULT 'correctness_first',
           selected_candidate_id TEXT,
           reason TEXT,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL,
           ended_at_ms INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_simulation_runs_project
           ON simulation_runs(project_dir, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_simulation_runs_status
           ON simulation_runs(status, updated_at_ms DESC);
         CREATE TABLE IF NOT EXISTS simulation_candidates (
           id TEXT PRIMARY KEY,
           run_id TEXT NOT NULL,
           label TEXT NOT NULL,
           approach TEXT NOT NULL DEFAULT '',
           worktree_dir TEXT,
           branch TEXT,
           session_id TEXT,
           thread_id TEXT,
           status TEXT NOT NULL,
           result TEXT,
           evidence TEXT,
           error TEXT,
           files_changed INTEGER NOT NULL DEFAULT 0,
           tests_passed INTEGER NOT NULL DEFAULT 0,
           tests_failed INTEGER NOT NULL DEFAULT 0,
           duration_ms INTEGER NOT NULL DEFAULT 0,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_simulation_candidates_run
           ON simulation_candidates(run_id, created_at_ms ASC);
         CREATE INDEX IF NOT EXISTS idx_simulation_candidates_status
           ON simulation_candidates(run_id, status);
         CREATE TABLE IF NOT EXISTS simulation_events (
           id TEXT PRIMARY KEY,
           run_id TEXT NOT NULL,
           candidate_id TEXT,
           kind TEXT NOT NULL,
           detail_json TEXT NOT NULL DEFAULT '{}',
           created_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_simulation_events_run
           ON simulation_events(run_id, created_at_ms ASC);",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

const RUN_COLUMNS: &str = "id, project_dir, base_branch, prompt, status, max_candidates, \
    selection_policy, selected_candidate_id, reason, created_at_ms, updated_at_ms, ended_at_ms";

const CANDIDATE_COLUMNS: &str = "id, run_id, label, approach, worktree_dir, branch, session_id, \
    thread_id, status, result, evidence, error, files_changed, tests_passed, tests_failed, \
    duration_ms, created_at_ms, updated_at_ms";

const EVENT_COLUMNS: &str = "id, run_id, candidate_id, kind, detail_json, created_at_ms";

fn row_to_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<SimulationRun> {
    Ok(SimulationRun {
        id: row.get(0)?,
        project_dir: row.get(1)?,
        base_branch: row.get(2)?,
        prompt: row.get(3)?,
        status: row.get(4)?,
        max_candidates: row.get::<_, i64>(5)?.max(0) as usize,
        selection_policy: row.get(6)?,
        selected_candidate_id: row.get(7)?,
        reason: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
        ended_at_ms: row.get(11)?,
    })
}

fn row_to_candidate(row: &rusqlite::Row<'_>) -> rusqlite::Result<SimulationCandidate> {
    Ok(SimulationCandidate {
        id: row.get(0)?,
        run_id: row.get(1)?,
        label: row.get(2)?,
        approach: row.get(3)?,
        worktree_dir: row.get(4)?,
        branch: row.get(5)?,
        session_id: row.get(6)?,
        thread_id: row.get(7)?,
        status: row.get(8)?,
        result: row.get(9)?,
        evidence: row.get(10)?,
        error: row.get(11)?,
        files_changed: row.get::<_, i64>(12)?.max(0),
        tests_passed: row.get::<_, i64>(13)?.max(0),
        tests_failed: row.get::<_, i64>(14)?.max(0),
        duration_ms: row.get::<_, i64>(15)?.max(0),
        created_at_ms: row.get(16)?,
        updated_at_ms: row.get(17)?,
    })
}

fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<SimulationEvent> {
    Ok(SimulationEvent {
        id: row.get(0)?,
        run_id: row.get(1)?,
        candidate_id: row.get(2)?,
        kind: row.get(3)?,
        detail_json: row.get(4)?,
        created_at_ms: row.get(5)?,
    })
}

fn trim_events(conn: &Connection, run_id: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM simulation_events
          WHERE run_id = ?1
            AND rowid NOT IN (
              SELECT rowid FROM simulation_events
               WHERE run_id = ?1
               ORDER BY created_at_ms DESC, rowid DESC
               LIMIT ?2
            )",
        params![run_id, MAX_EVENTS_PER_RUN as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn insert_event(
    conn: &Connection,
    run_id: &str,
    candidate_id: Option<&str>,
    kind: &str,
    detail: serde_json::Value,
    created_at_ms: i64,
) -> Result<(), String> {
    let detail_json = bounded_json(&detail, MAX_EVENT_DETAIL_CHARS);
    let id = format!("simevt-{}", uuid::Uuid::new_v4());
    conn.execute(
        "INSERT INTO simulation_events
           (id, run_id, candidate_id, kind, detail_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![&id, run_id, candidate_id, kind, &detail_json, created_at_ms],
    )
    .map_err(|e| e.to_string())?;
    trim_events(conn, run_id)?;
    Ok(())
}

fn prune_runs(conn: &Connection) -> Result<(), String> {
    let mut stmt = conn
        .prepare(
            "SELECT id FROM simulation_runs
              WHERE status IN ('completed', 'failed', 'cancelled')
              ORDER BY created_at_ms DESC, rowid DESC
              LIMIT -1 OFFSET ?1",
        )
        .map_err(|e| e.to_string())?;
    let ids: Vec<String> = stmt
        .query_map(params![MAX_RETAINED_RUNS as i64], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    for id in ids {
        conn.execute(
            "DELETE FROM simulation_events WHERE run_id = ?1",
            params![&id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM simulation_candidates WHERE run_id = ?1",
            params![&id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM simulation_runs WHERE id = ?1", params![&id])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn insert_run(conn: &Connection, run: &SimulationRun) -> Result<(), String> {
    conn.execute(
        "INSERT INTO simulation_runs
           (id, project_dir, base_branch, prompt, status, max_candidates,
            selection_policy, selected_candidate_id, reason, created_at_ms,
            updated_at_ms, ended_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            &run.id,
            &run.project_dir,
            &run.base_branch,
            &run.prompt,
            &run.status,
            run.max_candidates as i64,
            &run.selection_policy,
            &run.selected_candidate_id,
            &run.reason,
            run.created_at_ms,
            run.updated_at_ms,
            &run.ended_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    prune_runs(conn)?;
    Ok(())
}

fn insert_candidate(conn: &Connection, candidate: &SimulationCandidate) -> Result<(), String> {
    conn.execute(
        "INSERT INTO simulation_candidates
           (id, run_id, label, approach, worktree_dir, branch, session_id, thread_id,
            status, result, evidence, error, files_changed, tests_passed, tests_failed,
            duration_ms, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                 ?16, ?17, ?18)",
        params![
            &candidate.id,
            &candidate.run_id,
            &candidate.label,
            &candidate.approach,
            &candidate.worktree_dir,
            &candidate.branch,
            &candidate.session_id,
            &candidate.thread_id,
            &candidate.status,
            &candidate.result,
            &candidate.evidence,
            &candidate.error,
            candidate.files_changed,
            candidate.tests_passed,
            candidate.tests_failed,
            candidate.duration_ms,
            candidate.created_at_ms,
            candidate.updated_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn get_run(conn: &Connection, run_id: &str) -> Result<Option<SimulationRun>, String> {
    conn.query_row(
        &format!("SELECT {RUN_COLUMNS} FROM simulation_runs WHERE id = ?1"),
        params![run_id],
        row_to_run,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn list_runs(
    conn: &Connection,
    project_dir: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<SimulationRun>, String> {
    let limit = limit.unwrap_or(50).clamp(1, 200) as i64;
    let dir = project_dir.map(str::trim).filter(|value| !value.is_empty());
    let rows = match dir {
        Some(dir) => {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM simulation_runs
                      WHERE project_dir = ?1
                      ORDER BY created_at_ms DESC, rowid DESC
                      LIMIT ?2"
                ))
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map(params![dir, limit], row_to_run)
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?
        }
        None => {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM simulation_runs
                      ORDER BY created_at_ms DESC, rowid DESC
                      LIMIT ?1"
                ))
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map(params![limit], row_to_run)
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?
        }
    };
    Ok(rows)
}

fn get_candidates(conn: &Connection, run_id: &str) -> Result<Vec<SimulationCandidate>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {CANDIDATE_COLUMNS} FROM simulation_candidates
              WHERE run_id = ?1
              ORDER BY created_at_ms ASC, rowid ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![run_id], row_to_candidate)
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

fn get_events(conn: &Connection, run_id: &str) -> Result<Vec<SimulationEvent>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM simulation_events
              WHERE run_id = ?1
              ORDER BY created_at_ms ASC, rowid ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![run_id], row_to_event)
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

fn get_run_detail(conn: &Connection, run_id: &str) -> Result<SimulationRunDetail, String> {
    let run =
        get_run(conn, run_id)?.ok_or_else(|| format!("Simulation run not found: {run_id}"))?;
    let candidates = get_candidates(conn, run_id)?;
    let events = get_events(conn, run_id)?;
    Ok(SimulationRunDetail {
        run,
        candidates,
        events,
    })
}

fn mark_candidate_worktree(
    conn: &Connection,
    candidate_id: &str,
    worktree_dir: &str,
    branch: &str,
    now: i64,
) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE simulation_candidates
                SET worktree_dir = ?1, branch = ?2, updated_at_ms = ?3
              WHERE id = ?4 AND status IN ('queued', 'running')",
            params![worktree_dir, branch, now, candidate_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_candidate_running(
    conn: &Connection,
    candidate_id: &str,
    session_id: &str,
    thread_id: &str,
    now: i64,
) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE simulation_candidates
                SET status = 'running', session_id = ?1, thread_id = ?2,
                    error = NULL, updated_at_ms = ?3
              WHERE id = ?4 AND status IN ('queued', 'running')",
            params![session_id, thread_id, now, candidate_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_candidate_start_failed(
    conn: &Connection,
    candidate_id: &str,
    error: &str,
    now: i64,
) -> Result<bool, String> {
    let error = truncate_text(error, MAX_ERROR_CHARS);
    let changed = conn
        .execute(
            "UPDATE simulation_candidates
                SET status = 'failed', error = ?1, updated_at_ms = ?2
              WHERE id = ?3 AND status IN ('queued', 'running')",
            params![error, now, candidate_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

#[allow(clippy::too_many_arguments)]
fn mark_candidate_terminal(
    conn: &Connection,
    candidate_id: &str,
    status: &str,
    result: Option<&str>,
    evidence: Option<&str>,
    error: Option<&str>,
    files_changed: i64,
    tests_passed: i64,
    tests_failed: i64,
    duration_ms: i64,
    now: i64,
) -> Result<bool, String> {
    let result = result.map(|value| truncate_text(value, MAX_RESULT_CHARS));
    let evidence = evidence.map(|value| truncate_text(value, MAX_EVIDENCE_CHARS));
    let error = error.map(|value| truncate_text(value, MAX_ERROR_CHARS));
    let changed = conn
        .execute(
            "UPDATE simulation_candidates
                SET status = ?1, result = ?2, evidence = ?3, error = ?4,
                    files_changed = ?5, tests_passed = ?6, tests_failed = ?7,
                    duration_ms = ?8, updated_at_ms = ?9
              WHERE id = ?10 AND status IN ('queued', 'running')",
            params![
                status,
                result,
                evidence,
                error,
                files_changed.max(0),
                tests_passed.max(0),
                tests_failed.max(0),
                duration_ms.max(0),
                now,
                candidate_id
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_candidate_cancelled(
    conn: &Connection,
    candidate_id: &str,
    error: &str,
    duration_ms: i64,
    now: i64,
) -> Result<bool, String> {
    let error = truncate_text(error, MAX_ERROR_CHARS);
    let changed = conn
        .execute(
            "UPDATE simulation_candidates
                SET status = 'cancelled', error = COALESCE(error, ?1),
                    duration_ms = ?2, updated_at_ms = ?3
              WHERE id = ?4 AND status IN ('queued', 'running')",
            params![error, duration_ms.max(0), now, candidate_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_candidate_selected(
    conn: &Connection,
    run_id: &str,
    candidate_id: &str,
    now: i64,
) -> Result<bool, String> {
    let run =
        get_run(conn, run_id)?.ok_or_else(|| format!("Simulation run not found: {run_id}"))?;
    if run.status == "cancelled" {
        return Ok(false);
    }
    let candidates = get_candidates(conn, run_id)?;
    let Some(candidate) = candidates.iter().find(|c| c.id == candidate_id) else {
        return Ok(false);
    };
    if matches!(candidate.status.as_str(), "queued" | "running") {
        return Ok(false);
    }
    conn.execute(
        "UPDATE simulation_candidates
            SET status = 'completed', updated_at_ms = ?1
          WHERE run_id = ?2 AND status = 'selected' AND id <> ?3",
        params![now, run_id, candidate_id],
    )
    .map_err(|e| e.to_string())?;
    let changed = conn
        .execute(
            "UPDATE simulation_candidates
                SET status = 'selected', updated_at_ms = ?1
              WHERE id = ?2 AND run_id = ?3",
            params![now, candidate_id, run_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_run_running(conn: &Connection, run_id: &str, now: i64) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE simulation_runs
                SET status = 'running', updated_at_ms = ?1
              WHERE id = ?2 AND status IN ('planning', 'running')",
            params![now, run_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_run_failed(
    conn: &Connection,
    run_id: &str,
    reason: &str,
    now: i64,
) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE simulation_runs
                SET status = 'failed', reason = ?1, updated_at_ms = ?2,
                    ended_at_ms = COALESCE(ended_at_ms, ?2)
              WHERE id = ?3 AND status IN ('planning', 'running')",
            params![truncate_text(reason, MAX_ERROR_CHARS), now, run_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_run_cancelled(
    conn: &Connection,
    run_id: &str,
    reason: Option<&str>,
    now: i64,
) -> Result<bool, String> {
    let reason = reason.map(|value| truncate_text(value, MAX_ERROR_CHARS));
    let changed = conn
        .execute(
            "UPDATE simulation_runs
                SET status = 'cancelled', reason = COALESCE(?1, reason),
                    updated_at_ms = ?2, ended_at_ms = COALESCE(ended_at_ms, ?2)
              WHERE id = ?3 AND status IN ('planning', 'running')",
            params![reason, now, run_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

fn mark_run_completed(
    conn: &Connection,
    run_id: &str,
    selected_candidate_id: Option<&str>,
    reason: &str,
    now: i64,
) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE simulation_runs
                SET status = 'completed', selected_candidate_id = ?1, reason = ?2,
                    updated_at_ms = ?3, ended_at_ms = COALESCE(ended_at_ms, ?3)
              WHERE id = ?4 AND status <> 'cancelled'",
            params![
                selected_candidate_id,
                truncate_text(reason, MAX_ERROR_CHARS),
                now,
                run_id
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

// ---------------------------------------------------------------------------
// Git helpers
// ---------------------------------------------------------------------------

fn run_git(dir: &str, args: &[&str]) -> Result<String, String> {
    let output = crate::git::git_command(dir)
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            stderr
        })
    }
}

// ---------------------------------------------------------------------------
// Session monitoring
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SessionSnapshot {
    status: String,
    error: Option<String>,
    summary: Option<String>,
    started_at_ms: Option<i64>,
    ended_at_ms: Option<i64>,
}

fn session_snapshot(
    app: &AppHandle,
    project_dir: &str,
    session_id: &str,
) -> Option<SessionSnapshot> {
    {
        let sessions = crate::agent::harness::SESSIONS.lock();
        if let Some(state) = sessions.get(session_id) {
            return Some(SessionSnapshot {
                status: state.status.clone(),
                error: state.error.clone(),
                summary: state.last_summary.clone(),
                started_at_ms: Some(state.started_at_ms as i64),
                ended_at_ms: state.ended_at_ms.map(|value| value as i64),
            });
        }
    }
    // Fallback for a session no longer in the live registry: read its latest
    // durable `session.meta` row from the project database.
    let conn = crate::db::get_db_connection(app, project_dir).ok()?;
    let payload: Option<String> = conn
        .query_row(
            "SELECT payload FROM agent_events
              WHERE session_id = ?1 AND kind = 'session.meta'
              ORDER BY id DESC LIMIT 1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()
        .ok()?;
    let value: serde_json::Value = serde_json::from_str(&payload?).ok()?;
    Some(SessionSnapshot {
        status: value
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string(),
        error: value
            .get("error")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        summary: value
            .get("last_summary")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        started_at_ms: value.get("started_at_ms").and_then(|v| v.as_i64()),
        ended_at_ms: value.get("ended_at_ms").and_then(|v| v.as_i64()),
    })
}

fn session_is_running(session_id: &str) -> bool {
    let sessions = crate::agent::harness::SESSIONS.lock();
    match sessions.get(session_id) {
        Some(state) => {
            !state.abort
                && state.ended_at_ms.is_none()
                && map_session_terminal(&state.status).is_none()
        }
        None => false,
    }
}

fn resolve_timeout_ms(timeout_ms: Option<i64>) -> i64 {
    timeout_ms
        .map(|value| value.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS))
        .unwrap_or(DEFAULT_TIMEOUT_MS)
}

async fn monitor_run(app: AppHandle, run_id: String, timeout_ms: i64) {
    loop {
        tokio::time::sleep(MONITOR_POLL).await;

        let run = match db_conn(&app).and_then(|conn| get_run(&conn, &run_id)) {
            Ok(Some(run)) => run,
            _ => return,
        };
        if is_terminal_run_status(&run.status) {
            return;
        }
        let candidates = match db_conn(&app).and_then(|conn| get_candidates(&conn, &run_id)) {
            Ok(candidates) => candidates,
            Err(_) => return,
        };

        for candidate in candidates
            .iter()
            .filter(|c| matches!(c.status.as_str(), "queued" | "running"))
        {
            let now = now_ms();

            // Timeout a stuck running candidate and ask its session to abort.
            if candidate.status == "running"
                && now.saturating_sub(candidate.created_at_ms) > timeout_ms
            {
                if let Some(session_id) = candidate.session_id.as_deref() {
                    if session_is_running(session_id) {
                        let _ = crate::agent::harness::harness_abort(session_id.to_string()).await;
                    }
                }
                let error = format!(
                    "Simulation candidate timed out after {}s",
                    timeout_ms / 1_000
                );
                let duration_ms = now.saturating_sub(candidate.created_at_ms).max(0);
                if let Ok(conn) = db_conn(&app) {
                    if mark_candidate_terminal(
                        &conn,
                        &candidate.id,
                        "failed",
                        None,
                        None,
                        Some(&error),
                        0,
                        0,
                        0,
                        duration_ms,
                        now,
                    )
                    .unwrap_or(false)
                    {
                        let _ = insert_event(
                            &conn,
                            &run_id,
                            Some(&candidate.id),
                            "candidate.timed_out",
                            json!({ "error": error, "duration_ms": duration_ms }),
                            now,
                        );
                    }
                }
                continue;
            }

            let Some(session_id) = candidate.session_id.as_deref() else {
                // A queued candidate with no session should not outlive the
                // start command; settle it honestly instead of leaving it stuck.
                if candidate.status == "queued" {
                    let error = "Simulation candidate was never dispatched to a harness session";
                    if let Ok(conn) = db_conn(&app) {
                        if mark_candidate_start_failed(&conn, &candidate.id, error, now)
                            .unwrap_or(false)
                        {
                            let _ = insert_event(
                                &conn,
                                &run_id,
                                Some(&candidate.id),
                                "candidate.failed",
                                json!({ "error": error }),
                                now,
                            );
                        }
                    }
                }
                continue;
            };

            let Some(snapshot) = session_snapshot(&app, &run.project_dir, session_id) else {
                continue;
            };
            let terminal_status = map_session_terminal(&snapshot.status).or_else(|| {
                if snapshot.ended_at_ms.is_some() {
                    Some("completed")
                } else {
                    None
                }
            });
            let Some(status) = terminal_status else {
                continue;
            };

            let summary = snapshot
                .summary
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let result = summary.map(|value| truncate_text(value, MAX_RESULT_CHARS));
            let evidence = summary.map(|value| truncate_text(value, MAX_EVIDENCE_CHARS));
            let (tests_passed, tests_failed) = summary.map(parse_test_counts).unwrap_or((0, 0));
            let error = match status {
                "completed" => None,
                "cancelled" => snapshot
                    .error
                    .clone()
                    .or_else(|| Some("Session was cancelled".to_string())),
                _ => snapshot.error.clone().or_else(|| {
                    Some("Simulation session failed without an error message".to_string())
                }),
            };
            let error = error.map(|value| truncate_text(&value, MAX_ERROR_CHARS));

            let files_changed = match candidate.thread_id.as_deref() {
                Some(thread_id) if !thread_id.trim().is_empty() => {
                    match crate::agent::worktree::harness_thread_diff(thread_id.to_string()).await {
                        Ok(diff) => diff.files.len() as i64,
                        Err(_) => 0,
                    }
                }
                _ => 0,
            };
            let duration_ms = match (snapshot.started_at_ms, snapshot.ended_at_ms) {
                (Some(started), Some(ended)) => ended.saturating_sub(started).max(0),
                _ => now.saturating_sub(candidate.created_at_ms).max(0),
            };

            if let Ok(conn) = db_conn(&app) {
                if mark_candidate_terminal(
                    &conn,
                    &candidate.id,
                    status,
                    result.as_deref(),
                    evidence.as_deref(),
                    error.as_deref(),
                    files_changed,
                    tests_passed,
                    tests_failed,
                    duration_ms,
                    now,
                )
                .unwrap_or(false)
                {
                    let kind = format!("candidate.{status}");
                    let _ = insert_event(
                        &conn,
                        &run_id,
                        Some(&candidate.id),
                        &kind,
                        json!({
                            "status": status,
                            "tests_passed": tests_passed,
                            "tests_failed": tests_failed,
                            "files_changed": files_changed,
                            "duration_ms": duration_ms,
                            "error": error,
                        }),
                        now,
                    );
                }
            }
        }

        // Reload to see whether every candidate has settled.
        let conn = match db_conn(&app) {
            Ok(conn) => conn,
            Err(_) => return,
        };
        let current_run = match get_run(&conn, &run_id) {
            Ok(Some(run)) => run,
            _ => return,
        };
        if is_terminal_run_status(&current_run.status) {
            return;
        }
        let candidates = match get_candidates(&conn, &run_id) {
            Ok(candidates) => candidates,
            Err(_) => return,
        };
        if candidates
            .iter()
            .any(|c| matches!(c.status.as_str(), "queued" | "running"))
        {
            continue;
        }

        let now = now_ms();
        if let Some(winner) = select_best_candidate(&candidates) {
            let label = candidates
                .iter()
                .find(|c| c.id == winner)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| winner.clone());
            let reason = format!(
                "Auto-selected '{}' ({}) under {} policy",
                label, winner, SELECTION_POLICY
            );
            if mark_candidate_selected(&conn, &run_id, &winner, now).unwrap_or(false) {
                if mark_run_completed(&conn, &run_id, Some(&winner), &reason, now).unwrap_or(false)
                {
                    let _ = insert_event(
                        &conn,
                        &run_id,
                        Some(&winner),
                        "run.completed",
                        json!({ "selected_candidate_id": winner, "reason": reason }),
                        now,
                    );
                } else {
                    // Run settled concurrently (for example cancelled): undo
                    // the selection marker so it never outlives a cancelled run.
                    let _ = conn.execute(
                        "UPDATE simulation_candidates
                            SET status = 'completed', updated_at_ms = ?1
                          WHERE id = ?2 AND run_id = ?3 AND status = 'selected'",
                        params![now, &winner, &run_id],
                    );
                }
            }
        } else if candidates.iter().all(|c| c.status == "failed") {
            let reason = "All simulation candidates failed";
            if mark_run_failed(&conn, &run_id, reason, now).unwrap_or(false) {
                let _ = insert_event(
                    &conn,
                    &run_id,
                    None,
                    "run.failed",
                    json!({ "reason": reason }),
                    now,
                );
            }
        } else if candidates.iter().any(|c| c.status == "cancelled")
            && !candidates.iter().any(|c| c.status == "completed")
        {
            let reason = "All simulation candidates were cancelled or failed";
            if mark_run_cancelled(&conn, &run_id, Some(reason), now).unwrap_or(false) {
                let _ = insert_event(
                    &conn,
                    &run_id,
                    None,
                    "run.cancelled",
                    json!({ "reason": reason }),
                    now,
                );
            }
        } else {
            let reason = "No simulation candidate completed";
            if mark_run_failed(&conn, &run_id, reason, now).unwrap_or(false) {
                let _ = insert_event(
                    &conn,
                    &run_id,
                    None,
                    "run.failed",
                    json!({ "reason": reason }),
                    now,
                );
            }
        }
        return;
    }
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn simulation_gate(
    prompt: String,
    candidate_count: Option<usize>,
    project_dir: Option<String>,
) -> SimulationGate {
    let count = candidate_count.unwrap_or(MIN_CANDIDATES);
    should_simulate(&prompt, count, project_dir.as_deref().unwrap_or("."))
}

#[tauri::command]
pub fn simulation_plan(
    prompt: String,
    candidate_count: Option<usize>,
    project_dir: Option<String>,
    force: Option<bool>,
) -> Result<SimulationPlan, String> {
    let count = candidate_count.unwrap_or(MIN_CANDIDATES);
    if !(MIN_CANDIDATES..=MAX_CANDIDATES).contains(&count) {
        return Err(format!(
            "candidate_count must be between {} and {}",
            MIN_CANDIDATES, MAX_CANDIDATES
        ));
    }
    let gate = should_simulate(&prompt, count, project_dir.as_deref().unwrap_or("."));
    let forced = force.unwrap_or(false) || gate.forced;
    let approaches = propose_approaches(&prompt, count);
    let recommended = gate.allowed || forced;
    let cost_note = gate.cost_note.clone();
    Ok(SimulationPlan {
        gate,
        recommended,
        forced,
        candidate_count: count,
        approaches,
        selection_policy: SELECTION_POLICY.to_string(),
        cost_note,
    })
}

#[tauri::command]
pub async fn simulation_start(
    app_handle: AppHandle,
    input: SimulationStartInput,
) -> Result<SimulationRun, String> {
    let project_dir = input.project_dir.trim().to_string();
    let prompt = input.prompt.trim().to_string();
    if project_dir.is_empty() {
        return Err("A project directory is required.".to_string());
    }
    if prompt.is_empty() {
        return Err("A simulation prompt is required.".to_string());
    }
    if let Some(count) = input.candidate_count {
        if !(MIN_CANDIDATES..=MAX_CANDIDATES).contains(&count) {
            return Err(format!(
                "candidate_count must be between {} and {}",
                MIN_CANDIDATES, MAX_CANDIDATES
            ));
        }
    }
    let desired_count = input.candidate_count.unwrap_or(MIN_CANDIDATES);
    let approaches =
        normalize_approaches(&prompt, desired_count, input.candidates.unwrap_or_default())?;
    let candidate_count = approaches.len();
    let force = input.force.unwrap_or(false);
    let gate = should_simulate(&prompt, candidate_count, &project_dir);
    if !gate.allowed && !force {
        return Err(format!(
            "Simulation not recommended: {} {}",
            gate.reason, gate.cost_note
        ));
    }

    // Validate the git repository and base branch before creating any rows.
    run_git(&project_dir, &["rev-parse", "--show-toplevel"])
        .map_err(|_| format!("'{project_dir}' is not a git repository"))?;
    let requested_base = input
        .base_branch
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(base) = requested_base {
        if base.starts_with('-') {
            return Err("base branch must not start with '-'".to_string());
        }
        run_git(
            &project_dir,
            &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
        )
        .map_err(|_| format!("base branch '{base}' does not exist in this repository"))?;
    }
    let base_branch = match requested_base {
        Some(base) => base.to_string(),
        None => run_git(&project_dir, &["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap_or_else(|_| "HEAD".to_string()),
    };
    if !crate::projects::is_trusted(&project_dir) {
        return Err("Workspace is not trusted; trust it before starting a simulation.".to_string());
    }

    // The worktree and harness helpers look up the registered app handle.
    crate::agent::permission_store::register_app_handle(app_handle.clone());

    let now = now_ms();
    let run_id = format!("simrun-{}", uuid::Uuid::new_v4());
    let run = SimulationRun {
        id: run_id.clone(),
        project_dir: project_dir.clone(),
        base_branch: base_branch.clone(),
        prompt: prompt.clone(),
        status: "planning".to_string(),
        max_candidates: candidate_count,
        selection_policy: SELECTION_POLICY.to_string(),
        selected_candidate_id: None,
        reason: None,
        created_at_ms: now,
        updated_at_ms: now,
        ended_at_ms: None,
    };

    let mut candidates: Vec<SimulationCandidate> = Vec::with_capacity(candidate_count);
    let mut used_ids: Vec<String> = Vec::new();
    for approach in &approaches {
        let candidate_id = loop {
            let short: String = uuid::Uuid::new_v4()
                .simple()
                .to_string()
                .chars()
                .take(8)
                .collect();
            let candidate_id = format!("sim-{short}");
            if !used_ids.iter().any(|id| id == &candidate_id) {
                break candidate_id;
            }
        };
        used_ids.push(candidate_id.clone());
        candidates.push(SimulationCandidate {
            id: candidate_id.clone(),
            run_id: run_id.clone(),
            label: approach.label.clone(),
            approach: approach.approach.clone(),
            worktree_dir: None,
            branch: None,
            session_id: None,
            thread_id: Some(candidate_id),
            status: "queued".to_string(),
            result: None,
            evidence: None,
            error: None,
            files_changed: 0,
            tests_passed: 0,
            tests_failed: 0,
            duration_ms: 0,
            created_at_ms: now,
            updated_at_ms: now,
        });
    }

    {
        let conn = db_conn(&app_handle)?;
        insert_run(&conn, &run)?;
        insert_event(
            &conn,
            &run_id,
            None,
            "run.created",
            json!({
                "candidate_count": candidate_count,
                "forced": force,
                "gate": gate,
                "base_branch": base_branch,
                "selection_policy": SELECTION_POLICY,
            }),
            now,
        )?;
        for candidate in &candidates {
            insert_candidate(&conn, candidate)?;
            insert_event(
                &conn,
                &run_id,
                Some(&candidate.id),
                "candidate.queued",
                json!({ "label": candidate.label }),
                now,
            )?;
        }
    }

    let resolved = crate::provider_store::resolve_turn(None, None, None, None);
    let base_ref_for_worktree = requested_base.map(str::to_string);

    for candidate in &candidates {
        let thread_id = candidate.id.clone();
        let worktree = match crate::agent::worktree::harness_worktree_create(
            thread_id.clone(),
            project_dir.clone(),
            base_ref_for_worktree.clone(),
        )
        .await
        {
            Ok(worktree) => worktree,
            Err(error) => {
                let stamp = now_ms();
                if let Ok(conn) = db_conn(&app_handle) {
                    let _ = mark_candidate_start_failed(
                        &conn,
                        &candidate.id,
                        &format!("Worktree creation failed: {error}"),
                        stamp,
                    );
                    let _ = insert_event(
                        &conn,
                        &run_id,
                        Some(&candidate.id),
                        "candidate.failed",
                        json!({
                            "stage": "worktree",
                            "error": truncate_text(&error, MAX_ERROR_CHARS),
                        }),
                        stamp,
                    );
                }
                continue;
            }
        };

        let stamp = now_ms();
        if let Ok(conn) = db_conn(&app_handle) {
            let _ = mark_candidate_worktree(
                &conn,
                &candidate.id,
                &worktree.worktree_dir,
                &worktree.branch,
                stamp,
            );
            let _ = insert_event(
                &conn,
                &run_id,
                Some(&candidate.id),
                "candidate.worktree_created",
                json!({
                    "worktree_dir": &worktree.worktree_dir,
                    "branch": &worktree.branch,
                    "base_sha": &worktree.base_sha,
                }),
                stamp,
            );
        }

        // Cancellation can race worktree creation: never start a session for a
        // candidate that is no longer queued/running.
        let still_active = db_conn(&app_handle)
            .ok()
            .and_then(|conn| get_candidates(&conn, &run_id).ok())
            .and_then(|list| list.into_iter().find(|c| c.id == candidate.id))
            .is_some_and(|c| matches!(c.status.as_str(), "queued" | "running"));
        if !still_active {
            continue;
        }

        let session_id = uuid::Uuid::new_v4().to_string();
        let opts = crate::agent::harness::HarnessOptions {
            dir: project_dir.clone(),
            session_id: Some(session_id.clone()),
            thread_id: Some(thread_id.clone()),
            prompt: build_candidate_prompt(&prompt, &candidate.label, &candidate.approach),
            attachments: Vec::new(),
            system_prompt: None,
            history: None,
            model: Some(resolved.model.clone()),
            endpoint_url: None,
            api_key: None,
            max_turns: None,
            mode: Some("work".to_string()),
            continuity_block: None,
            provider: Some(resolved.provider.clone()),
            thinking_mode: None,
            thinking_level: None,
            skills: None,
            worktree: Some(worktree.worktree_dir.clone()),
            remote_server_id: None,
            fallback_provider: None,
            fallback_model: None,
            fallback_endpoint_url: None,
            fallback_api_key: None,
            fresh: None,
            auto_approve_plan: Some(true),
            scheduled_task_id: None,
        };

        match crate::agent::harness::start_session_for_bot(app_handle.clone(), opts).await {
            Ok(started_session_id) => {
                let stamp = now_ms();
                let mut marked_running = false;
                if let Ok(conn) = db_conn(&app_handle) {
                    marked_running = mark_candidate_running(
                        &conn,
                        &candidate.id,
                        &started_session_id,
                        &thread_id,
                        stamp,
                    )
                    .unwrap_or(false);
                    if marked_running {
                        let _ = insert_event(
                            &conn,
                            &run_id,
                            Some(&candidate.id),
                            "candidate.started",
                            json!({
                                "session_id": &started_session_id,
                                "thread_id": &thread_id,
                                "worktree_dir": &worktree.worktree_dir,
                                "branch": &worktree.branch,
                            }),
                            stamp,
                        );
                    }
                }
                if !marked_running && session_is_running(&started_session_id) {
                    // The run was cancelled while this session was starting.
                    let _ = crate::agent::harness::harness_abort(started_session_id).await;
                }
            }
            Err(error) => {
                let stamp = now_ms();
                if let Ok(conn) = db_conn(&app_handle) {
                    let _ = mark_candidate_start_failed(
                        &conn,
                        &candidate.id,
                        &format!("Session start failed: {error}"),
                        stamp,
                    );
                    let _ = insert_event(
                        &conn,
                        &run_id,
                        Some(&candidate.id),
                        "candidate.failed",
                        json!({
                            "stage": "session",
                            "error": truncate_text(&error, MAX_ERROR_CHARS),
                        }),
                        stamp,
                    );
                }
            }
        }
    }

    let (run, has_running) = {
        let conn = db_conn(&app_handle)?;
        let candidates_now = get_candidates(&conn, &run_id)?;
        let running_count = candidates_now
            .iter()
            .filter(|c| c.status == "running")
            .count();
        let failed_count = candidates_now
            .iter()
            .filter(|c| c.status == "failed")
            .count();
        let stamp = now_ms();
        if running_count > 0 {
            let marked = mark_run_running(&conn, &run_id, stamp)?;
            if marked {
                let _ = insert_event(
                    &conn,
                    &run_id,
                    None,
                    "run.running",
                    json!({
                        "running": running_count,
                        "failed": failed_count,
                        "candidates": candidates_now.len(),
                    }),
                    stamp,
                )?;
            }
            let run = get_run(&conn, &run_id)?
                .ok_or_else(|| format!("Simulation run not found: {run_id}"))?;
            let has_running = marked && !is_terminal_run_status(&run.status);
            (run, has_running)
        } else {
            let reason = if failed_count > 0 {
                "All simulation candidates failed to start".to_string()
            } else {
                "No simulation candidate could be started".to_string()
            };
            let marked = mark_run_failed(&conn, &run_id, &reason, stamp)?;
            if marked {
                let _ = insert_event(
                    &conn,
                    &run_id,
                    None,
                    "run.failed",
                    json!({ "reason": reason, "failed": failed_count }),
                    stamp,
                )?;
            }
            let run = get_run(&conn, &run_id)?
                .ok_or_else(|| format!("Simulation run not found: {run_id}"))?;
            (run, false)
        }
    };

    if has_running {
        let timeout_ms = resolve_timeout_ms(input.timeout_ms);
        let app_bg = app_handle.clone();
        let run_bg = run_id.clone();
        tokio::spawn(async move {
            monitor_run(app_bg, run_bg, timeout_ms).await;
        });
    }

    Ok(run)
}

#[tauri::command]
pub fn simulation_get(
    app_handle: AppHandle,
    run_id: String,
) -> Result<SimulationRunDetail, String> {
    let run_id = run_id.trim();
    if run_id.is_empty() {
        return Err("run_id is required.".to_string());
    }
    let conn = db_conn(&app_handle)?;
    get_run_detail(&conn, run_id)
}

#[tauri::command]
pub fn simulation_list(
    app_handle: AppHandle,
    project_dir: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<SimulationRun>, String> {
    let conn = db_conn(&app_handle)?;
    list_runs(&conn, project_dir.as_deref(), limit)
}

#[tauri::command]
pub fn simulation_select(
    app_handle: AppHandle,
    run_id: String,
    candidate_id: String,
) -> Result<SimulationRun, String> {
    let run_id = run_id.trim().to_string();
    let candidate_id = candidate_id.trim().to_string();
    if run_id.is_empty() || candidate_id.is_empty() {
        return Err("run_id and candidate_id are required.".to_string());
    }
    let conn = db_conn(&app_handle)?;
    let run =
        get_run(&conn, &run_id)?.ok_or_else(|| format!("Simulation run not found: {run_id}"))?;
    if run.status == "cancelled" {
        return Err("This simulation run was cancelled and cannot be selected.".to_string());
    }
    let candidates = get_candidates(&conn, &run_id)?;
    let candidate = candidates
        .iter()
        .find(|c| c.id == candidate_id)
        .ok_or_else(|| {
            format!("Simulation candidate '{candidate_id}' does not belong to run '{run_id}'.")
        })?;
    if matches!(candidate.status.as_str(), "queued" | "running") {
        return Err(
            "Candidate is still running; wait for it to finish or cancel the run first."
                .to_string(),
        );
    }
    let now = now_ms();
    let label = candidate.label.clone();
    if !mark_candidate_selected(&conn, &run_id, &candidate_id, now)? {
        return Err(format!(
            "Could not select simulation candidate '{candidate_id}'."
        ));
    }
    let reason = format!("Manually selected candidate '{label}' ({candidate_id})");
    mark_run_completed(&conn, &run_id, Some(&candidate_id), &reason, now)?;
    insert_event(
        &conn,
        &run_id,
        Some(&candidate_id),
        "run.selected",
        json!({
            "candidate_id": candidate_id,
            "label": label,
            "manual": true,
        }),
        now,
    )?;
    get_run(&conn, &run_id)?.ok_or_else(|| format!("Simulation run not found: {run_id}"))
}

#[tauri::command]
pub async fn simulation_cancel(app_handle: AppHandle, run_id: String) -> Result<bool, String> {
    let run_id = run_id.trim().to_string();
    if run_id.is_empty() {
        return Err("run_id is required.".to_string());
    }
    let run = {
        let conn = db_conn(&app_handle)?;
        get_run(&conn, &run_id)?
    };
    let Some(run) = run else {
        return Ok(false);
    };
    if is_terminal_run_status(&run.status) {
        return Ok(false);
    }
    let candidates = {
        let conn = db_conn(&app_handle)?;
        get_candidates(&conn, &run_id)?
    };
    let plan = plan_cancellation(&candidates);
    for session_id in &plan.abort_session_ids {
        if session_is_running(session_id) {
            let _ = crate::agent::harness::harness_abort(session_id.clone()).await;
        }
    }
    let now = now_ms();
    let conn = db_conn(&app_handle)?;
    let mut cancelled_candidates = 0usize;
    for update in &plan.candidate_updates {
        let duration_ms = now.saturating_sub(update.created_at_ms).max(0);
        if mark_candidate_cancelled(&conn, &update.id, "Cancelled by user", duration_ms, now)? {
            cancelled_candidates += 1;
            let _ = insert_event(
                &conn,
                &run_id,
                Some(&update.id),
                "candidate.cancelled",
                json!({ "reason": "Cancelled by user" }),
                now,
            );
        }
    }
    let changed = mark_run_cancelled(&conn, &run_id, Some("Cancelled by user"), now)?;
    if changed {
        let _ = insert_event(
            &conn,
            &run_id,
            None,
            "run.cancelled",
            json!({
                "reason": "Cancelled by user",
                "candidates_cancelled": cancelled_candidates,
            }),
            now,
        );
    }
    Ok(changed)
}

/// Explicit cleanup for a finished/cancelled run. Removes unselected candidate
/// worktrees (keeping their branches) and never touches the selected candidate
/// or any user checkout.
#[tauri::command]
pub async fn simulation_prune(app_handle: AppHandle, run_id: String) -> Result<usize, String> {
    let run_id = run_id.trim().to_string();
    if run_id.is_empty() {
        return Err("run_id is required.".to_string());
    }
    let (run, candidates) = {
        let conn = db_conn(&app_handle)?;
        let run = get_run(&conn, &run_id)?
            .ok_or_else(|| format!("Simulation run not found: {run_id}"))?;
        let candidates = get_candidates(&conn, &run_id)?;
        (run, candidates)
    };
    if !is_terminal_run_status(&run.status) {
        return Err(
            "Finish or cancel the simulation run before pruning its worktrees.".to_string(),
        );
    }
    crate::agent::permission_store::register_app_handle(app_handle.clone());
    let mut removed = 0usize;
    for candidate in &candidates {
        if run.selected_candidate_id.as_deref() == Some(candidate.id.as_str()) {
            continue;
        }
        let Some(thread_id) = candidate.thread_id.as_deref() else {
            continue;
        };
        if crate::agent::worktree::get(thread_id).is_none() {
            continue;
        }
        match crate::agent::worktree::harness_worktree_remove(thread_id.to_string(), Some(true))
            .await
        {
            Ok(()) => {
                removed += 1;
                if let Ok(conn) = db_conn(&app_handle) {
                    let _ = insert_event(
                        &conn,
                        &run_id,
                        Some(&candidate.id),
                        "candidate.worktree_pruned",
                        json!({ "thread_id": thread_id }),
                        now_ms(),
                    );
                }
            }
            Err(error) => {
                if let Ok(conn) = db_conn(&app_handle) {
                    let _ = insert_event(
                        &conn,
                        &run_id,
                        Some(&candidate.id),
                        "candidate.prune_failed",
                        json!({ "error": truncate_text(&error, MAX_ERROR_CHARS) }),
                        now_ms(),
                    );
                }
            }
        }
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn
    }

    fn sample_run(id: &str, status: &str, created_at_ms: i64) -> SimulationRun {
        SimulationRun {
            id: id.to_string(),
            project_dir: "C:/work/demo".to_string(),
            base_branch: "main".to_string(),
            prompt: "Refactor the auth pipeline across multiple files".to_string(),
            status: status.to_string(),
            max_candidates: 2,
            selection_policy: SELECTION_POLICY.to_string(),
            selected_candidate_id: None,
            reason: None,
            created_at_ms,
            updated_at_ms: created_at_ms,
            ended_at_ms: None,
        }
    }

    fn sample_candidate(
        id: &str,
        run_id: &str,
        status: &str,
        tests_passed: i64,
        tests_failed: i64,
        evidence: Option<&str>,
        duration_ms: i64,
        created_at_ms: i64,
    ) -> SimulationCandidate {
        SimulationCandidate {
            id: id.to_string(),
            run_id: run_id.to_string(),
            label: format!("label-{id}"),
            approach: "approach instructions".to_string(),
            worktree_dir: None,
            branch: None,
            session_id: None,
            thread_id: Some(id.to_string()),
            status: status.to_string(),
            result: None,
            evidence: evidence.map(str::to_string),
            error: None,
            files_changed: 0,
            tests_passed,
            tests_failed,
            duration_ms,
            created_at_ms,
            updated_at_ms: created_at_ms,
        }
    }

    // -- Gate heuristics -----------------------------------------------------

    #[test]
    fn gate_rejects_simple_one_line_tasks() {
        let gate = should_simulate("Fix typo in README", 2, "C:/repo");
        assert!(!gate.allowed);
        assert!(!gate.forced);
        assert!(!gate.recommended);
        assert!(gate.reason.to_lowercase().contains("simple"));
        assert!(gate.cost_note.contains("2x"));
        assert_eq!(gate.complexity_score, 0);
    }

    #[test]
    fn gate_accepts_complex_failing_multi_file_architectural_and_uncertain_work() {
        let cases = [
            "Fix the failing tests in the auth module",
            "Refactor the parser across multiple files",
            "Redesign the scheduling architecture",
            "Investigate the unclear root cause of the slowdown; not sure where it lives",
        ];
        for prompt in cases {
            let gate = should_simulate(prompt, 3, "C:/repo");
            assert!(gate.allowed, "expected allowed for: {prompt} -> {gate:?}");
            assert!(gate.recommended);
            assert!(!gate.signals.is_empty());
            assert!(gate.cost_note.contains("3x"));
            assert_eq_f64(gate.estimated_cost_multiplier, 3.0);
        }
    }

    #[test]
    fn gate_accepts_explicit_force_phrase_even_for_simple_task() {
        let gate = should_simulate("simulate this typo fix", 2, "C:/repo");
        assert!(gate.allowed);
        assert!(gate.forced);
        assert!(gate.reason.to_lowercase().contains("explicit"));
    }

    #[test]
    fn gate_requires_at_least_two_candidates_and_project_dir() {
        let too_few = should_simulate(
            "Refactor the auth pipeline across multiple files",
            1,
            "C:/repo",
        );
        assert!(!too_few.allowed);
        assert!(too_few.reason.contains("between 2 and 4"));

        let too_many = should_simulate(
            "Refactor the auth pipeline across multiple files",
            5,
            "C:/repo",
        );
        assert!(!too_many.allowed);

        let no_project =
            should_simulate("Refactor the auth pipeline across multiple files", 2, "   ");
        assert!(!no_project.allowed);
        assert!(no_project.reason.contains("project directory"));

        let empty_prompt = should_simulate("", 2, "C:/repo");
        assert!(!empty_prompt.allowed);
        assert!(empty_prompt.reason.contains("prompt"));
    }

    fn assert_eq_f64(left: f64, right: f64) {
        assert!((left - right).abs() < 1e-9, "{left} != {right}");
    }

    // -- Approach planning ---------------------------------------------------

    #[test]
    fn propose_approaches_bounds_count_and_keeps_labels_distinct() {
        for count in 2..=4 {
            let approaches = propose_approaches("Refactor the pipeline", count);
            assert_eq!(approaches.len(), count);
            let mut labels: Vec<&str> = approaches.iter().map(|a| a.label.as_str()).collect();
            labels.sort_unstable();
            labels.dedup();
            assert_eq!(labels.len(), count);
            for approach in &approaches {
                assert!(!approach.approach.trim().is_empty());
            }
        }
        assert_eq!(propose_approaches("anything", 0).len(), 2);
        assert_eq!(propose_approaches("anything", 1).len(), 2);
        assert_eq!(propose_approaches("anything", 99).len(), 4);
    }

    #[test]
    fn propose_approaches_is_deterministic_and_prompt_aware() {
        let first = propose_approaches("Fix the failing test suite", 2);
        let second = propose_approaches("Fix the failing test suite", 2);
        assert_eq!(first, second);
        assert_eq!(first[0].label, "verify-first");

        let arch = propose_approaches("Refactor architecture across multiple files", 2);
        assert_eq!(arch[0].label, "alternative-architecture");

        let investigate = propose_approaches("Investigate unclear root cause", 2);
        assert_eq!(investigate[0].label, "investigate-first");

        let all = propose_approaches("anything", 4);
        let mut labels: Vec<&str> = all.iter().map(|a| a.label.as_str()).collect();
        labels.sort_unstable();
        assert_eq!(
            labels,
            vec![
                "alternative-architecture",
                "investigate-first",
                "minimal-change",
                "verify-first"
            ]
        );
    }

    #[test]
    fn normalize_approaches_validates_custom_candidates_and_dedupes_labels() {
        let custom = vec![
            SimulationCandidateInput {
                label: "  ".to_string(),
                approach: "".to_string(),
            },
            SimulationCandidateInput {
                label: "fix".to_string(),
                approach: "do the fix".to_string(),
            },
            SimulationCandidateInput {
                label: "FIX".to_string(),
                approach: "".to_string(),
            },
        ];
        let approaches = normalize_approaches("prompt", 2, custom).unwrap();
        assert_eq!(approaches.len(), 3);
        assert_eq!(approaches[0].label, "candidate-1");
        assert!(!approaches[0].approach.is_empty());
        assert_eq!(approaches[1].label, "fix");
        assert_eq!(approaches[2].label, "FIX-2");
        assert!(!approaches[2].approach.is_empty());

        let too_few = vec![SimulationCandidateInput {
            label: "one".to_string(),
            approach: "x".to_string(),
        }];
        assert!(normalize_approaches("prompt", 2, too_few).is_err());

        let too_many: Vec<_> = (0..5)
            .map(|i| SimulationCandidateInput {
                label: format!("c{i}"),
                approach: "x".to_string(),
            })
            .collect();
        assert!(normalize_approaches("prompt", 2, too_many).is_err());
        assert!(normalize_approaches("prompt", 1, Vec::new()).is_err());
    }

    #[test]
    fn candidate_prompt_contains_original_approach_and_verification_requirements() {
        let prompt = build_candidate_prompt("Original request", "verify-first", "Run tests first");
        assert!(prompt.contains("Original request"));
        assert!(prompt.contains("verify-first"));
        assert!(prompt.contains("Run tests first"));
        assert!(prompt.to_lowercase().contains("verification"));
        assert!(prompt.to_lowercase().contains("report"));
    }

    // -- Selection -----------------------------------------------------------

    #[test]
    fn selection_prefers_completed_tests_green_and_evidence() {
        let candidates = vec![
            sample_candidate("failed", "run", "failed", 99, 0, Some("all green"), 1, 0),
            sample_candidate("no-evidence", "run", "completed", 5, 0, None, 1, 0),
            sample_candidate("red-tests", "run", "completed", 0, 0, Some("ok"), 1, 0),
            sample_candidate(
                "slow-green",
                "run",
                "completed",
                2,
                1,
                Some("2 passed, 1 failed"),
                500,
                0,
            ),
            sample_candidate(
                "fast-green",
                "run",
                "completed",
                4,
                0,
                Some("4 passed, 0 failed"),
                100,
                0,
            ),
            sample_candidate("running", "run", "running", 100, 0, Some("ok"), 1, 0),
        ];
        assert_eq!(
            select_best_candidate(&candidates).as_deref(),
            Some("fast-green")
        );
    }

    #[test]
    fn selection_falls_back_to_evidence_then_duration_then_stable_order() {
        let no_green = vec![
            sample_candidate("a", "run", "completed", 0, 0, None, 10, 0),
            sample_candidate("b", "run", "completed", 0, 0, Some("verified"), 900, 0),
        ];
        assert_eq!(select_best_candidate(&no_green).as_deref(), Some("b"));

        let tie = vec![
            sample_candidate("first", "run", "completed", 1, 0, Some("ok"), 100, 0),
            sample_candidate("second", "run", "completed", 1, 0, Some("ok"), 100, 0),
        ];
        assert_eq!(select_best_candidate(&tie).as_deref(), Some("first"));

        let none_completed = vec![
            sample_candidate("failed", "run", "failed", 5, 0, Some("ok"), 1, 0),
            sample_candidate("cancelled", "run", "cancelled", 5, 0, Some("ok"), 1, 0),
            sample_candidate("selected", "run", "selected", 5, 0, Some("ok"), 1, 0),
        ];
        assert_eq!(select_best_candidate(&none_completed), None);
        assert_eq!(select_best_candidate(&[]), None);
    }

    // -- Cancellation (pure) -------------------------------------------------

    #[test]
    fn cancellation_plan_only_cancels_active_candidates_and_aborts_their_sessions() {
        let mut running = sample_candidate("running", "run", "running", 0, 0, None, 0, 100);
        running.session_id = Some("sess-1".to_string());
        let mut queued = sample_candidate("queued", "run", "queued", 0, 0, None, 0, 200);
        queued.session_id = None;
        let mut active_dup = sample_candidate("running-2", "run", "running", 0, 0, None, 0, 300);
        active_dup.session_id = Some("sess-1".to_string());
        let completed = sample_candidate("done", "run", "completed", 1, 0, Some("ok"), 10, 50);
        let selected = sample_candidate("chosen", "run", "selected", 1, 0, Some("ok"), 10, 60);
        let failed = sample_candidate("failed", "run", "failed", 0, 0, None, 0, 70);
        let cancelled = sample_candidate("old", "run", "cancelled", 0, 0, None, 0, 80);

        let plan = plan_cancellation(&[
            running, queued, active_dup, completed, selected, failed, cancelled,
        ]);
        let ids: Vec<&str> = plan
            .candidate_updates
            .iter()
            .map(|update| update.id.as_str())
            .collect();
        assert_eq!(ids, vec!["running", "queued", "running-2"]);
        assert_eq!(plan.abort_session_ids, vec!["sess-1".to_string()]);
        assert_eq!(plan.candidate_updates[0].created_at_ms, 100);
        assert!(plan_cancellation(&[]).candidate_updates.is_empty());
    }

    // -- Evidence parsing ----------------------------------------------------

    #[test]
    fn test_counts_parse_numeric_and_qualitative_evidence() {
        assert_eq!(parse_test_counts(""), (0, 0));
        assert_eq!(
            parse_test_counts("test result: ok. 12 passed; 0 failed"),
            (12, 0)
        );
        assert_eq!(parse_test_counts("5 tests passed, 2 tests failed"), (5, 2));
        assert_eq!(parse_test_counts("passed: 3, failed: 1"), (3, 1));
        assert_eq!(parse_test_counts("All tests pass after the fix"), (1, 0));
        assert_eq!(
            parse_test_counts("The test failed before the change"),
            (0, 1)
        );
        assert_eq!(parse_test_counts("No test runner available"), (0, 0));
    }

    // -- DB schema / CRUD / events / status transitions ----------------------

    #[test]
    fn schema_crud_events_and_status_transitions_roundtrip() {
        let conn = conn();
        let now = 1_000;
        let run = sample_run("run-1", "planning", now);
        insert_run(&conn, &run).unwrap();

        let first = sample_candidate("sim-1", "run-1", "queued", 0, 0, None, 0, now);
        let second = sample_candidate("sim-2", "run-1", "queued", 0, 0, None, 0, now + 1);
        insert_candidate(&conn, &first).unwrap();
        insert_candidate(&conn, &second).unwrap();
        insert_event(&conn, "run-1", None, "run.created", json!({"n": 2}), now).unwrap();
        insert_event(
            &conn,
            "run-1",
            Some("sim-1"),
            "candidate.queued",
            json!({}),
            now,
        )
        .unwrap();

        let detail = get_run_detail(&conn, "run-1").unwrap();
        assert_eq!(detail.run.status, "planning");
        assert_eq!(detail.run.max_candidates, 2);
        assert_eq!(detail.candidates.len(), 2);
        assert_eq!(detail.events.len(), 2);
        assert_eq!(detail.candidates[0].id, "sim-1");

        assert!(mark_candidate_worktree(&conn, "sim-1", "C:/wt/a", "haru/sim-1", now + 2).unwrap());
        assert!(mark_candidate_running(&conn, "sim-1", "sess-a", "sim-1", now + 3).unwrap());
        assert!(mark_candidate_worktree(&conn, "sim-2", "C:/wt/b", "haru/sim-2", now + 2).unwrap());
        assert!(mark_candidate_start_failed(&conn, "sim-2", "boom", now + 3).unwrap());
        assert!(mark_run_running(&conn, "run-1", now + 4).unwrap());

        let mid = get_run_detail(&conn, "run-1").unwrap();
        assert_eq!(mid.run.status, "running");
        assert_eq!(mid.candidates[0].status, "running");
        assert_eq!(mid.candidates[0].session_id.as_deref(), Some("sess-a"));
        assert_eq!(mid.candidates[0].branch.as_deref(), Some("haru/sim-1"));
        assert_eq!(mid.candidates[1].status, "failed");
        assert_eq!(mid.candidates[1].error.as_deref(), Some("boom"));

        assert!(mark_candidate_terminal(
            &conn,
            "sim-1",
            "completed",
            Some("Implemented and verified"),
            Some("4 passed, 0 failed"),
            None,
            3,
            4,
            0,
            250,
            now + 10,
        )
        .unwrap());
        // A second terminal update is ignored once the candidate settled.
        assert!(!mark_candidate_terminal(
            &conn,
            "sim-1",
            "failed",
            None,
            None,
            Some("late"),
            0,
            0,
            0,
            0,
            now + 11
        )
        .unwrap());

        assert!(mark_candidate_selected(&conn, "run-1", "sim-1", now + 12).unwrap());
        assert!(mark_run_completed(
            &conn,
            "run-1",
            Some("sim-1"),
            "Auto-selected sim-1",
            now + 12
        )
        .unwrap());
        insert_event(
            &conn,
            "run-1",
            Some("sim-1"),
            "run.completed",
            json!({"selected_candidate_id": "sim-1"}),
            now + 12,
        )
        .unwrap();

        let done = get_run_detail(&conn, "run-1").unwrap();
        assert_eq!(done.run.status, "completed");
        assert_eq!(done.run.selected_candidate_id.as_deref(), Some("sim-1"));
        assert_eq!(done.run.reason.as_deref(), Some("Auto-selected sim-1"));
        assert_eq!(done.run.ended_at_ms, Some(now + 12));
        assert_eq!(done.candidates[0].status, "selected");
        assert_eq!(done.candidates[0].files_changed, 3);
        assert_eq!(done.candidates[0].tests_passed, 4);
        assert_eq!(done.candidates[0].tests_failed, 0);
        assert_eq!(done.candidates[0].duration_ms, 250);
        assert_eq!(
            done.candidates[0].evidence.as_deref(),
            Some("4 passed, 0 failed")
        );
        assert_eq!(done.events.last().unwrap().kind, "run.completed");

        // Selecting the other candidate reverts the previous selected marker
        // and updates the already-completed run's winner/reason.
        assert!(mark_candidate_selected(&conn, "run-1", "sim-2", now + 20).unwrap());
        assert!(mark_run_completed(
            &conn,
            "run-1",
            Some("sim-2"),
            "Manually selected sim-2",
            now + 20
        )
        .unwrap());
        let reselected = get_candidates(&conn, "run-1").unwrap();
        assert_eq!(reselected[0].status, "completed");
        assert_eq!(reselected[1].status, "selected");
        let updated_run = get_run(&conn, "run-1").unwrap().unwrap();
        assert_eq!(updated_run.selected_candidate_id.as_deref(), Some("sim-2"));
        assert_eq!(
            updated_run.reason.as_deref(),
            Some("Manually selected sim-2")
        );

        let listed = list_runs(&conn, Some("C:/work/demo"), Some(10)).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(list_runs(&conn, Some("C:/other"), None).unwrap().is_empty());
        assert!(list_runs(&conn, None, Some(1)).unwrap().len() <= 1);
        assert!(get_run(&conn, "missing").unwrap().is_none());
        assert!(get_run_detail(&conn, "missing").is_err());
    }

    #[test]
    fn cancellation_status_update_keeps_terminal_candidates_untouched() {
        let conn = conn();
        insert_run(&conn, &sample_run("run-cancel", "running", 100)).unwrap();
        let mut running = sample_candidate("sim-r", "run-cancel", "running", 0, 0, None, 0, 100);
        running.session_id = Some("sess-r".to_string());
        let completed = sample_candidate(
            "sim-done",
            "run-cancel",
            "completed",
            1,
            0,
            Some("ok"),
            10,
            100,
        );
        insert_candidate(&conn, &running).unwrap();
        insert_candidate(&conn, &completed).unwrap();

        assert!(mark_candidate_cancelled(&conn, "sim-r", "Cancelled by user", 55, 200).unwrap());
        assert!(
            !mark_candidate_cancelled(&conn, "sim-done", "Cancelled by user", 55, 200).unwrap()
        );
        assert!(mark_run_cancelled(&conn, "run-cancel", Some("Cancelled by user"), 200).unwrap());
        assert!(!mark_run_cancelled(&conn, "run-cancel", Some("again"), 201).unwrap());

        let detail = get_run_detail(&conn, "run-cancel").unwrap();
        assert_eq!(detail.run.status, "cancelled");
        assert_eq!(detail.run.ended_at_ms, Some(200));
        assert_eq!(detail.candidates[0].status, "cancelled");
        assert_eq!(detail.candidates[0].duration_ms, 55);
        assert_eq!(detail.candidates[1].status, "completed");
        assert!(is_terminal_run_status(&detail.run.status));
    }

    #[test]
    fn events_are_bounded_per_run_and_detail_json_stays_valid() {
        let conn = conn();
        insert_run(&conn, &sample_run("run-events", "planning", 1)).unwrap();
        for index in 0..(MAX_EVENTS_PER_RUN + 20) {
            insert_event(
                &conn,
                "run-events",
                None,
                "tick",
                json!({"index": index}),
                1_000 + index as i64,
            )
            .unwrap();
        }
        let events = get_events(&conn, "run-events").unwrap();
        assert_eq!(events.len(), MAX_EVENTS_PER_RUN);
        // Oldest events were trimmed; the newest survive.
        let first: serde_json::Value = serde_json::from_str(&events[0].detail_json).unwrap();
        assert_eq!(first["index"], 20);
        let last: serde_json::Value =
            serde_json::from_str(&events.last().unwrap().detail_json).unwrap();
        assert_eq!(last["index"], MAX_EVENTS_PER_RUN + 19);

        let huge = json!({ "blob": "x".repeat(MAX_EVENT_DETAIL_CHARS * 2) });
        insert_event(&conn, "run-events", None, "huge", huge, 99_999).unwrap();
        let events = get_events(&conn, "run-events").unwrap();
        assert_eq!(events.len(), MAX_EVENTS_PER_RUN);
        let parsed: serde_json::Value =
            serde_json::from_str(&events.last().unwrap().detail_json).unwrap();
        assert_eq!(parsed["truncated"], true);
    }

    #[test]
    fn runs_are_bounded_while_active_runs_survive_pruning() {
        let conn = conn();
        // One active run must never be pruned.
        insert_run(&conn, &sample_run("active", "running", 10_000_000)).unwrap();
        for index in 0..(MAX_RETAINED_RUNS + 5) {
            let id = format!("run-{index}");
            let run = sample_run(&id, "completed", index as i64);
            insert_run(&conn, &run).unwrap();
            let candidate = sample_candidate(
                &format!("cand-{index}"),
                &id,
                "completed",
                1,
                0,
                Some("ok"),
                10,
                index as i64,
            );
            insert_candidate(&conn, &candidate).unwrap();
            insert_event(&conn, &id, None, "run.completed", json!({}), index as i64).unwrap();
        }
        let total_runs: i64 = conn
            .query_row("SELECT COUNT(*) FROM simulation_runs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total_runs, (MAX_RETAINED_RUNS + 1) as i64);
        assert!(get_run(&conn, "active").unwrap().is_some());
        // Oldest terminal runs (and their candidates/events) were pruned.
        assert!(get_run(&conn, "run-0").unwrap().is_none());
        assert!(get_candidates(&conn, "run-0").unwrap().is_empty());
        assert!(get_events(&conn, "run-0").unwrap().is_empty());
        assert!(get_run(&conn, &format!("run-{}", MAX_RETAINED_RUNS + 4))
            .unwrap()
            .is_some());
    }

    #[test]
    fn list_runs_filters_by_project_and_orders_newest_first() {
        let conn = conn();
        let mut old = sample_run("old", "completed", 100);
        old.project_dir = "C:/a".to_string();
        let mut new = sample_run("new", "completed", 300);
        new.project_dir = "C:/a".to_string();
        let mut other = sample_run("other", "completed", 200);
        other.project_dir = "C:/b".to_string();
        insert_run(&conn, &old).unwrap();
        insert_run(&conn, &new).unwrap();
        insert_run(&conn, &other).unwrap();

        let a = list_runs(&conn, Some("C:/a"), None).unwrap();
        assert_eq!(
            a.iter().map(|run| run.id.as_str()).collect::<Vec<_>>(),
            vec!["new", "old"]
        );
        let all = list_runs(&conn, None, None).unwrap();
        assert_eq!(
            all.iter().map(|run| run.id.as_str()).collect::<Vec<_>>(),
            vec!["new", "other", "old"]
        );
        assert_eq!(list_runs(&conn, Some("C:/a"), Some(1)).unwrap().len(), 1);
    }
}
