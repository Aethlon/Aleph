//! Phase 13: the persistent EVO supervisor.
//!
//! The supervisor is a durable job queue plus a bounded, deterministic tick.
//! It runs *after* foreground work settles, owns no execution authority, makes
//! no model calls by default and never changes an outcome, the active pointer
//! or a genome. Jobs are idempotent: diagnostics are keyed by episode and
//! cause, proposals are deduplicated, and a crash between a job and its
//! completion marker only re-runs work that is safe to repeat.

use std::collections::BTreeMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::outcome::FailureCategory;
use super::{diagnostics, experiments, population, proposals, store};

pub const MAX_JOBS_PER_TICK: usize = 3;
pub const MIN_TICK_INTERVAL_MS: i64 = 30_000;
const MAX_ATTEMPTS: i64 = 3;

pub const JOB_DIAGNOSE: &str = "diagnose";
pub const JOB_POPULATION: &str = "population";
pub const JOB_EXPERIMENT_EVAL: &str = "experiment_eval";
pub const JOB_PROPOSE: &str = "propose";
pub const JOB_KNOWLEDGE_REFRESH: &str = "knowledge_refresh";

/// Background work is bounded and preemptible. Paid model calls are opt-in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourcePolicy {
    pub max_jobs_per_tick: usize,
    pub allow_model_calls: bool,
    pub min_interval_ms: i64,
}

impl Default for ResourcePolicy {
    fn default() -> Self {
        Self {
            max_jobs_per_tick: MAX_JOBS_PER_TICK,
            allow_model_calls: false,
            min_interval_ms: MIN_TICK_INTERVAL_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub scope: String,
    pub job: String,
    pub payload: Value,
    pub priority: i64,
    pub status: String,
    pub attempts: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct TickReport {
    pub skipped: bool,
    pub ran: Vec<String>,
    pub failed: Vec<String>,
    pub proposals: usize,
    pub queued: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticRow {
    pub cause: String,
    pub count: usize,
}

pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_evo_paused(scope TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS haru_evo_traces(
            scope TEXT NOT NULL, session TEXT NOT NULL, payload TEXT NOT NULL,
            PRIMARY KEY(scope, session));
        CREATE TABLE IF NOT EXISTS haru_evo_supervisor (
            scope TEXT PRIMARY KEY,
            last_tick_ms INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS haru_evo_supervisor_jobs (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            job TEXT NOT NULL,
            payload_json TEXT NOT NULL DEFAULT '{}',
            priority INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'pending',
            attempts INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_supervisor_jobs_scope
            ON haru_evo_supervisor_jobs(scope, status, priority DESC, created_at_ms);
        CREATE TABLE IF NOT EXISTS haru_evo_diagnostics (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            episode_id TEXT NOT NULL,
            cause TEXT NOT NULL,
            confidence REAL NOT NULL,
            evidence_json TEXT NOT NULL DEFAULT '[]',
            created_at_ms INTEGER NOT NULL,
            UNIQUE(episode_id, cause)
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_diagnostics_scope
            ON haru_evo_diagnostics(scope, created_at_ms DESC);
        CREATE TABLE IF NOT EXISTS haru_evo_reports (
            scope TEXT NOT NULL,
            kind TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (scope, kind)
        );",
    )
    .map_err(|e| format!("evo supervisor schema: {e}"))
}

/// Queue a job unless an identical pending one already exists.
pub fn enqueue(
    conn: &Connection,
    scope: &str,
    job: &str,
    priority: i64,
    payload: Value,
) -> Result<bool, String> {
    let payload_json = payload.to_string();
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM haru_evo_supervisor_jobs
             WHERE scope = ?1 AND job = ?2 AND payload_json = ?3 AND status = 'pending'
             LIMIT 1",
            params![scope, job, payload_json],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("evo supervisor enqueue lookup: {e}"))?;
    if existing.is_some() {
        return Ok(false);
    }
    let now = store::now_ms();
    let inserted = conn
        .execute(
            "INSERT INTO haru_evo_supervisor_jobs
            (id, scope, job, payload_json, priority, status, attempts, created_at_ms, updated_at_ms)
         SELECT ?1, ?2, ?3, ?4, ?5, 'pending', 0, ?6, ?6
         WHERE NOT EXISTS (SELECT 1 FROM haru_evo_supervisor_jobs
           WHERE scope=?2 AND job=?3 AND payload_json=?4 AND status='pending')",
            params![
                uuid::Uuid::new_v4().to_string(),
                scope,
                job,
                payload_json,
                priority,
                now
            ],
        )
        .map_err(|e| format!("evo supervisor enqueue: {e}"))?;
    Ok(inserted == 1)
}

pub fn enqueue_for_episode(
    conn: &Connection,
    scope: &str,
    episode_id: &str,
) -> Result<bool, String> {
    enqueue(
        conn,
        scope,
        JOB_DIAGNOSE,
        10,
        json!({ "episode_id": episode_id }),
    )
}

fn map_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    let payload: String = row.get(3)?;
    Ok(Job {
        id: row.get(0)?,
        scope: row.get(1)?,
        job: row.get(2)?,
        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
        priority: row.get(4)?,
        status: row.get(5)?,
        attempts: row.get(6)?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

fn due_jobs(conn: &Connection, scope: &str, limit: usize) -> Result<Vec<Job>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, scope, job, payload_json, priority, status, attempts,
                    created_at_ms, updated_at_ms
             FROM haru_evo_supervisor_jobs
             WHERE scope = ?1 AND status = 'pending'
             ORDER BY priority DESC, created_at_ms ASC LIMIT ?2",
        )
        .map_err(|e| format!("evo supervisor due: {e}"))?;
    let rows = stmt
        .query_map(params![scope, limit as i64], map_job)
        .map_err(|e| format!("evo supervisor due: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("evo supervisor job row: {e}"))
}

fn mark(conn: &Connection, id: &str, status: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE haru_evo_supervisor_jobs SET status = ?2, updated_at_ms = ?3 WHERE id = ?1",
        params![id, status, store::now_ms()],
    )
    .map_err(|e| format!("evo supervisor mark: {e}"))?;
    Ok(())
}

fn mark_retry(conn: &Connection, id: &str, attempts: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE haru_evo_supervisor_jobs SET attempts = ?2, updated_at_ms = ?3 WHERE id = ?1",
        params![id, attempts, store::now_ms()],
    )
    .map_err(|e| format!("evo supervisor retry: {e}"))?;
    Ok(())
}

pub fn control(conn: &Connection, scope: &str, action: &str) -> Result<usize, String> {
    let sql=match action {
        "pause"=>"INSERT OR IGNORE INTO haru_evo_paused(scope) VALUES(?)",
        "resume"=>"DELETE FROM haru_evo_paused WHERE scope=?",
        "cancel"=>"UPDATE haru_evo_supervisor_jobs SET status='cancelled' WHERE scope=? AND status='pending'",
        _=>return Err("Unknown supervisor action".into())
    };
    conn.execute(sql, [scope]).map_err(|e| e.to_string())
}

pub fn pending_count(conn: &Connection, scope: &str) -> Result<usize, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM haru_evo_supervisor_jobs WHERE scope = ?1 AND status = 'pending'",
        params![scope],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count as usize)
    .map_err(|e| format!("evo supervisor count: {e}"))
}

/// Scopes that still have queued work, for the background scheduler.
pub fn scopes_with_pending(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT scope FROM haru_evo_supervisor_jobs
             WHERE status = 'pending' AND scope NOT IN (SELECT scope FROM haru_evo_paused)
             ORDER BY scope ASC",
        )
        .map_err(|e| format!("evo supervisor scopes: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("evo supervisor scopes: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("evo supervisor scope row: {e}"))
}

/// One scheduler pass over every scope with pending work. Each scope keeps
/// its own interval and job cap; one failing scope never stops the others.
pub fn tick_all(
    conn: &mut Connection,
    policy: &ResourcePolicy,
) -> Result<Vec<(String, TickReport)>, String> {
    let scopes = scopes_with_pending(conn)?;
    let mut out = Vec::new();
    for scope in scopes {
        if busy() {
            break;
        }
        match tick(conn, &scope, policy) {
            Ok(report) => out.push((scope, report)),
            Err(error) => {
                tracing::warn!(target: "haru::evo", %error, %scope, "supervisor tick failed");
            }
        }
    }
    Ok(out)
}

pub fn save_report(
    conn: &Connection,
    scope: &str,
    kind: &str,
    payload: &Value,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO haru_evo_reports (scope, kind, payload_json, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(scope, kind) DO UPDATE SET
            payload_json = excluded.payload_json,
            updated_at_ms = excluded.updated_at_ms",
        params![scope, kind, payload.to_string(), store::now_ms()],
    )
    .map_err(|e| format!("evo supervisor report: {e}"))?;
    Ok(())
}

pub fn reports(conn: &Connection, scope: &str) -> Result<BTreeMap<String, Value>, String> {
    let mut stmt = conn
        .prepare("SELECT kind, payload_json FROM haru_evo_reports WHERE scope = ?1")
        .map_err(|e| format!("evo supervisor reports: {e}"))?;
    let rows = stmt
        .query_map(params![scope], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("evo supervisor reports: {e}"))?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (kind, raw) = row.map_err(|e| format!("evo supervisor report row: {e}"))?;
        out.insert(kind, serde_json::from_str(&raw).unwrap_or(Value::Null));
    }
    Ok(out)
}

pub fn diagnostics_summary(conn: &Connection, scope: &str) -> Result<Vec<DiagnosticRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT cause, COUNT(*) FROM haru_evo_diagnostics
             WHERE scope = ?1 GROUP BY cause ORDER BY COUNT(*) DESC, cause ASC",
        )
        .map_err(|e| format!("evo diagnostics summary: {e}"))?;
    let rows = stmt
        .query_map(params![scope], |row| {
            Ok(DiagnosticRow {
                cause: row.get(0)?,
                count: row.get::<_, i64>(1)? as usize,
            })
        })
        .map_err(|e| format!("evo diagnostics summary: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("evo diagnostics row: {e}"))
}

/// What one diagnosed episode actually did, for the investigator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticEvidence {
    pub episode_id: String,
    pub outcome: String,
    pub tool_calls: u32,
    pub duration_ms: u64,
}

/// A bounded, evidence-backed hypothesis attached to a proposal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Investigation {
    pub cause: String,
    pub episodes: usize,
    pub false_completions: usize,
    pub median_tool_calls: u32,
    pub recommended_check: String,
    pub summary: String,
}

pub fn investigate(cause: &str, evidence: &[DiagnosticEvidence]) -> Investigation {
    let episodes = evidence.len();
    let false_completions = evidence
        .iter()
        .filter(|row| row.outcome == "false_completion")
        .count();
    let mut calls: Vec<u32> = evidence.iter().map(|row| row.tool_calls).collect();
    calls.sort_unstable();
    let median_tool_calls = if calls.is_empty() {
        0
    } else {
        calls[calls.len() / 2]
    };
    let recommended_check = match diagnostics::FailureCause::parse(cause) {
        Some(diagnostics::FailureCause::BoundaryBlindness) => {
            "Add an inclusive-boundary test for the suspected range."
        }
        Some(diagnostics::FailureCause::ConcurrencyBlindness) => {
            "Reproduce with overlapping operations before editing."
        }
        Some(diagnostics::FailureCause::VerificationGap) => {
            "Run the covering tests and attach their output."
        }
        Some(diagnostics::FailureCause::ContextLoss) => {
            "Check what compaction dropped from the instructions."
        }
        Some(diagnostics::FailureCause::PlanningFailure) => {
            "Replan from the current evidence before editing."
        }
        Some(diagnostics::FailureCause::PrematureCompletion) => {
            "Require a passing check before claiming completion."
        }
        Some(diagnostics::FailureCause::ProviderInstability) => {
            "Retry on a healthy provider before judging the strategy."
        }
        _ => "Re-run the failing task with the recorded evidence.",
    };
    Investigation {
        cause: cause.to_string(),
        episodes,
        false_completions,
        median_tool_calls,
        recommended_check: recommended_check.to_string(),
        summary: format!(
            "{episodes} diagnosed episode(s), {false_completions} false completion(s), median {median_tool_calls} tool call(s)."
        ),
    }
}

/// Idempotent by `(episode_id, cause)`: a crashed tick can safely re-run.
fn save_diagnoses(
    conn: &Connection,
    scope: &str,
    episode_id: &str,
    diagnoses: &[diagnostics::Diagnosis],
) -> Result<(), String> {
    for diagnosis in diagnoses {
        conn.execute(
            "INSERT OR IGNORE INTO haru_evo_diagnostics
                (id, scope, episode_id, cause, confidence, evidence_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                uuid::Uuid::new_v4().to_string(),
                scope,
                episode_id,
                diagnosis.cause.as_str(),
                diagnosis.confidence,
                serde_json::to_string(&diagnosis.evidence).unwrap_or_else(|_| "[]".into()),
                store::now_ms()
            ],
        )
        .map_err(|e| format!("evo diagnosis insert: {e}"))?;
    }
    Ok(())
}

fn diagnosis_evidence(
    conn: &Connection,
    scope: &str,
    cause: &str,
    limit: usize,
) -> Result<Vec<DiagnosticEvidence>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT d.episode_id, e.outcome, e.tool_calls, e.duration_ms
             FROM haru_evo_diagnostics d
             JOIN haru_evo_episodes e ON e.id = d.episode_id
             WHERE d.scope = ?1 AND d.cause = ?2
             ORDER BY d.created_at_ms DESC LIMIT ?3",
        )
        .map_err(|e| format!("evo diagnosis evidence: {e}"))?;
    let rows = stmt
        .query_map(params![scope, cause, limit as i64], |row| {
            Ok(DiagnosticEvidence {
                episode_id: row.get(0)?,
                outcome: row.get(1)?,
                tool_calls: row.get::<_, i64>(2)?.max(0) as u32,
                duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
            })
        })
        .map_err(|e| format!("evo diagnosis evidence: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("evo diagnosis evidence row: {e}"))
}

fn episode_categories(conn: &Connection, episode_id: &str) -> Result<Vec<FailureCategory>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT category FROM haru_evo_outcomes
             WHERE episode_id = ?1 AND category IS NOT NULL ORDER BY created_at_ms ASC",
        )
        .map_err(|e| format!("evo diagnosis categories: {e}"))?;
    let rows = stmt
        .query_map(params![episode_id], |row| row.get::<_, String>(0))
        .map_err(|e| format!("evo diagnosis categories: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let raw = row.map_err(|e| format!("evo diagnosis category: {e}"))?;
        if let Some(category) = FailureCategory::parse(&raw) {
            out.push(category);
        }
    }
    Ok(out)
}

fn run_job(
    conn: &Connection,
    scope: &str,
    job: &Job,
    policy: &ResourcePolicy,
) -> Result<String, String> {
    match job.job.as_str() {
        JOB_DIAGNOSE => {
            let episode_id = job
                .payload
                .get("episode_id")
                .and_then(Value::as_str)
                .ok_or("diagnose job without an episode id")?;
            let Some(episode) = store::get_episode(conn, episode_id)? else {
                return Ok("skipped: episode is gone".to_string());
            };
            let categories = episode_categories(conn, episode_id)?;
            let diagnoses = diagnostics::diagnose(&episode, &categories);
            save_diagnoses(conn, scope, episode_id, &diagnoses)?;
            let summary = diagnostics_summary(conn, scope)?;
            save_report(
                conn,
                scope,
                "diagnostics",
                &serde_json::to_value(&summary).map_err(|e| e.to_string())?,
            )?;
            if summary.iter().any(|row| row.count >= 2) {
                enqueue(
                    conn,
                    scope,
                    JOB_PROPOSE,
                    5,
                    json!({"reason": "repeated diagnosis"}),
                )?;
            }
            Ok(format!("{} diagnoses", diagnoses.len()))
        }
        JOB_POPULATION => {
            let strategies = store::list_strategies_for_scope(conn, scope)?;
            let episodes = super::judged(conn, scope, None)?;
            let windows: Vec<_> = episodes.chunks(50).take(2).map(|batch| {
                json!({
                    "sessions":batch.iter().map(|e|&e.session_id).collect::<Vec<_>>(),
                    "solved":batch.iter().filter(|e|e.outcome==super::EpisodeOutcome::VerifiedSuccess).count(),
                    "false_completions":batch.iter().filter(|e|e.outcome==super::EpisodeOutcome::FalseCompletion).count(),
                    "timeouts":batch.iter().filter(|e|e.outcome==super::EpisodeOutcome::Timeout).count(),
                    "mean_ms":batch.iter().map(|e|e.duration_ms as f64).sum::<f64>()/batch.len() as f64
                })
            }).collect();
            save_report(conn, scope, "judged_windows", &json!(windows))?;
            let costs = super::trace::token_costs(conn, scope).unwrap_or_default();
            let members = population::members_with_token_costs(&episodes, &strategies, &costs);
            let plan =
                population::plan_generation(&members, &population::GenerationConfig::default());
            save_report(conn, scope, "generation_plan", &json!(plan))?;
            let summary = population::summarize(&members);
            save_report(
                conn,
                scope,
                "population",
                &serde_json::to_value(&summary).map_err(|e| e.to_string())?,
            )?;
            Ok(format!(
                "{} members, frontier {}",
                summary.size,
                summary.frontier.len()
            ))
        }
        JOB_EXPERIMENT_EVAL => {
            let mut accepted = 0usize;
            for experiment in experiments::list(conn, scope, 20)? {
                if experiment.status != "running" {
                    continue;
                }
                let verdict = experiments::evaluate(&experiment);
                let enough = experiment
                    .arms
                    .iter()
                    .all(|arm| arm.trials >= experiment.min_trials);
                let status = if verdict.accepted {
                    "accepted"
                } else if enough {
                    "rejected"
                } else {
                    "running"
                };
                experiments::set_status(conn, scope, &experiment.id, status, Some(&verdict))?;
                if verdict.accepted {
                    accepted += 1;
                    if let Some(winner) = &verdict.winner {
                        proposals::create(
                            conn,
                            scope,
                            "experiment",
                            &format!("Promote '{winner}' after a matched experiment"),
                            &format!(
                                "P(better) = {:.3} with {}+ decisive runs per arm",
                                verdict.probability, experiment.min_trials
                            ),
                            json!({"experiment": experiment.id, "winner": winner}),
                        )?;
                    }
                }
            }
            Ok(format!("{accepted} accepted"))
        }
        JOB_PROPOSE => {
            let summary = diagnostics_summary(conn, scope)?;
            let mut created = 0usize;
            for row in summary.iter().filter(|row| row.count >= 2).take(3) {
                let kind = match diagnostics::FailureCause::parse(&row.cause) {
                    Some(diagnostics::FailureCause::ContextLoss)
                    | Some(diagnostics::FailureCause::PlanningFailure) => "harness",
                    Some(diagnostics::FailureCause::BoundaryBlindness)
                    | Some(diagnostics::FailureCause::ConcurrencyBlindness) => "vanta",
                    _ => "strategy",
                };
                let investigation = investigate(
                    &row.cause,
                    &diagnosis_evidence(conn, scope, &row.cause, 20)?,
                );
                let payload = json!({
                    "cause": row.cause,
                    "count": row.count,
                    "investigation": investigation,
                    "model_investigation": policy.allow_model_calls,
                });
                if proposals::create(
                    conn,
                    scope,
                    kind,
                    &format!("Address repeated {} failures", row.cause),
                    &investigation.summary,
                    payload,
                )?
                .is_some()
                {
                    created += 1;
                }
            }
            Ok(if created > 0 {
                "proposed".to_string()
            } else {
                "no new proposals".to_string()
            })
        }
        JOB_KNOWLEDGE_REFRESH => {
            let indexed = crate::vanta::commands::cached_index_size(scope);
            save_report(
                conn,
                scope,
                "knowledge",
                &json!({"indexed_files": indexed, "source": "vanta"}),
            )?;
            Ok("knowledge report".to_string())
        }
        other => Err(format!("unknown supervisor job '{other}'")),
    }
}

static ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub struct Foreground;
impl Foreground {
    pub fn enter() -> Self {
        ACTIVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}
impl Drop for Foreground {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}
fn busy() -> bool {
    ACTIVE.load(std::sync::atomic::Ordering::SeqCst) != 0
}

pub fn start(app: tauri::AppHandle) {
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                if busy() {
                    continue;
                }
                let handle = app.clone();
                let result = tauri::async_runtime::spawn_blocking(move || {
                    super::configure_from_app_handle(&handle)?;
                    let mut conn = super::open_connection()?;
                    conn.busy_timeout(std::time::Duration::from_millis(50))
                        .map_err(|e| e.to_string())?;
                    tick_all(&mut conn, &ResourcePolicy::default())
                })
                .await;
                if !matches!(result, Ok(Ok(_))) {
                    tracing::warn!("EVO scheduler pass interrupted; retrying next interval");
                }
            }
        });
    });
}

/// One bounded tick. Runs at most `policy.max_jobs_per_tick` jobs and at most
/// once per `policy.min_interval_ms` per scope.
pub fn tick(
    conn: &mut Connection,
    scope: &str,
    policy: &ResourcePolicy,
) -> Result<TickReport, String> {
    store::ensure_schema(conn)?;
    // Serialize manual and scheduled passes, including their side effects.
    // A process exit rolls back both the work and its acknowledgement.
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let report = drain(&tx, scope, policy)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(report)
}

fn drain(conn: &Connection, scope: &str, policy: &ResourcePolicy) -> Result<TickReport, String> {
    if busy()
        || conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM haru_evo_paused WHERE scope=?1)",
                [scope],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| e.to_string())?
    {
        return Ok(TickReport {
            skipped: true,
            ..Default::default()
        });
    }
    let now = store::now_ms();
    let last: i64 = conn
        .query_row(
            "SELECT last_tick_ms FROM haru_evo_supervisor WHERE scope = ?1",
            params![scope],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("evo supervisor clock: {e}"))?
        .unwrap_or(0);
    if last > 0 && now.saturating_sub(last) < policy.min_interval_ms {
        return Ok(TickReport {
            skipped: true,
            ..TickReport::default()
        });
    }
    conn.execute(
        "INSERT INTO haru_evo_supervisor (scope, last_tick_ms) VALUES (?1, ?2)
         ON CONFLICT(scope) DO UPDATE SET last_tick_ms = excluded.last_tick_ms",
        params![scope, now],
    )
    .map_err(|e| format!("evo supervisor clock: {e}"))?;

    let jobs = due_jobs(conn, scope, policy.max_jobs_per_tick.max(1))?;
    let mut report = TickReport::default();
    for job in jobs {
        if busy() {
            break;
        }
        conn.execute_batch("SAVEPOINT evo_job")
            .map_err(|e| e.to_string())?;
        match run_job(conn, scope, &job, policy) {
            Ok(outcome) => {
                mark(conn, &job.id, "done")?;
                if outcome == "proposed" {
                    report.proposals += 1;
                }
                report.ran.push(format!("{}: {outcome}", job.job));
            }
            Err(error) => {
                conn.execute_batch("ROLLBACK TO evo_job")
                    .map_err(|e| e.to_string())?;
                let attempts = job.attempts + 1;
                if attempts >= MAX_ATTEMPTS {
                    mark(conn, &job.id, "failed")?;
                } else {
                    mark_retry(conn, &job.id, attempts)?;
                }
                report.failed.push(format!("{}: {error}", job.job));
            }
        }
        conn.execute_batch("RELEASE evo_job")
            .map_err(|e| e.to_string())?;
    }
    conn.execute("DELETE FROM haru_evo_supervisor_jobs WHERE rowid IN
        (SELECT rowid FROM haru_evo_supervisor_jobs WHERE scope=? AND status IN ('done','failed','cancelled')
        ORDER BY updated_at_ms DESC,rowid DESC LIMIT -1 OFFSET 500)",[scope]).map_err(|e|e.to_string())?;
    report.queued = pending_count(conn, scope)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        store::ensure_schema(&conn).unwrap();
        conn
    }

    fn policy() -> ResourcePolicy {
        ResourcePolicy {
            max_jobs_per_tick: 3,
            allow_model_calls: false,
            min_interval_ms: 0,
        }
    }

    fn insert_diagnosis(conn: &Connection, scope: &str, episode: &str, cause: &str) {
        conn.execute(
            "INSERT INTO haru_evo_diagnostics
                (id, scope, episode_id, cause, confidence, evidence_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, 0.6, '[]', ?5)",
            params![
                uuid::Uuid::new_v4().to_string(),
                scope,
                episode,
                cause,
                store::now_ms()
            ],
        )
        .unwrap();
    }

    #[test]
    fn pause_survives_reopen_and_contention_does_not_consume_work() {
        let path = std::env::temp_dir().join(format!("evo-{}.sqlite", uuid::Uuid::new_v4()));
        let first = Connection::open(&path).unwrap();
        store::ensure_schema(&first).unwrap();
        enqueue(&first, "a", JOB_KNOWLEDGE_REFRESH, 1, json!({})).unwrap();
        control(&first, "a", "pause").unwrap();
        drop(first);
        let mut db = Connection::open(&path).unwrap();
        db.busy_timeout(std::time::Duration::ZERO).unwrap();
        assert!(tick(&mut db, "a", &policy()).unwrap().skipped);
        control(&db, "a", "resume").unwrap();
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(tick(&mut db, "a", &policy()).is_err());
        drop(other);
        assert_eq!(pending_count(&db, "a").unwrap(), 1);
        assert_eq!(control(&db, "b", "cancel").unwrap(), 0);
        assert_eq!(tick(&mut db, "a", &policy()).unwrap().ran.len(), 1);
        assert!(tick(&mut db, "a", &policy()).unwrap().ran.is_empty());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn jobs_are_deduplicated_while_pending() {
        let conn = conn();
        assert!(enqueue(&conn, "scope", JOB_POPULATION, 1, json!({})).unwrap());
        assert!(!enqueue(&conn, "scope", JOB_POPULATION, 1, json!({})).unwrap());
        assert_eq!(pending_count(&conn, "scope").unwrap(), 1);
    }

    #[test]
    fn tick_consumes_jobs_and_reports() {
        let mut conn = conn();
        enqueue(&conn, "scope", JOB_POPULATION, 1, json!({})).unwrap();
        let report = tick(&mut conn, "scope", &policy()).unwrap();
        assert!(!report.skipped);
        assert_eq!(report.ran.len(), 1);
        assert!(report.ran[0].starts_with("population:"));
        assert_eq!(report.queued, 0);
        assert!(reports(&conn, "scope").unwrap().contains_key("population"));
    }

    #[test]
    fn tick_respects_the_interval() {
        let mut conn = conn();
        let slow = ResourcePolicy {
            min_interval_ms: 60_000,
            ..policy()
        };
        tick(&mut conn, "scope", &slow).unwrap();
        let second = tick(&mut conn, "scope", &slow).unwrap();
        assert!(second.skipped);
    }

    #[test]
    fn repeated_diagnoses_produce_reviewable_proposals() {
        let mut conn = conn();
        insert_diagnosis(&conn, "scope", "ep-1", "planning_failure");
        insert_diagnosis(&conn, "scope", "ep-2", "planning_failure");
        enqueue(&conn, "scope", JOB_PROPOSE, 5, json!({"reason": "test"})).unwrap();
        let report = tick(&mut conn, "scope", &policy()).unwrap();
        assert_eq!(report.proposals, 1);
        let rows = proposals::list(&conn, "scope", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "harness");
        assert_eq!(rows[0].status, proposals::STATUS_PENDING);
        // A second tick must not duplicate the pending proposal.
        tick(&mut conn, "scope", &policy()).unwrap();
        assert_eq!(proposals::list(&conn, "scope", 10).unwrap().len(), 1);
    }

    #[test]
    fn knowledge_refresh_records_a_vanta_report() {
        let mut conn = conn();
        enqueue(&conn, "scope", JOB_KNOWLEDGE_REFRESH, 1, json!({})).unwrap();
        tick(&mut conn, "scope", &policy()).unwrap();
        let report = reports(&conn, "scope").unwrap();
        let knowledge = report.get("knowledge").expect("knowledge report");
        assert_eq!(knowledge["source"], "vanta");
    }

    #[test]
    fn failed_jobs_retry_then_stop() {
        let mut conn = conn();
        enqueue(&conn, "scope", "unknown_job", 1, json!({})).unwrap();
        for _ in 0..MAX_ATTEMPTS {
            let report = tick(&mut conn, "scope", &policy()).unwrap();
            assert_eq!(report.failed.len(), 1);
        }
        assert_eq!(pending_count(&conn, "scope").unwrap(), 0);
    }

    #[test]
    fn the_investigator_summarizes_evidence_and_recommends_a_check() {
        let evidence = vec![
            DiagnosticEvidence {
                episode_id: "e1".into(),
                outcome: "false_completion".into(),
                tool_calls: 4,
                duration_ms: 100,
            },
            DiagnosticEvidence {
                episode_id: "e2".into(),
                outcome: "verification_failed".into(),
                tool_calls: 12,
                duration_ms: 200,
            },
            DiagnosticEvidence {
                episode_id: "e3".into(),
                outcome: "false_completion".into(),
                tool_calls: 8,
                duration_ms: 300,
            },
        ];
        let out = investigate("boundary_blindness", &evidence);
        assert_eq!(out.episodes, 3);
        assert_eq!(out.false_completions, 2);
        assert_eq!(out.median_tool_calls, 8);
        assert!(out.recommended_check.contains("boundary"));
        assert!(out.summary.contains("3 diagnosed"));
    }

    #[test]
    fn diagnoses_are_idempotent_by_episode_and_cause() {
        let conn = conn();
        let row = diagnostics::Diagnosis {
            cause: diagnostics::FailureCause::PlanningFailure,
            confidence: 0.6,
            evidence: vec!["x".into()],
        };
        save_diagnoses(&conn, "scope", "ep-1", std::slice::from_ref(&row)).unwrap();
        save_diagnoses(&conn, "scope", "ep-1", &[row]).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM haru_evo_diagnostics", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn tick_all_serves_every_scope_with_pending_work() {
        let mut conn = conn();
        enqueue(&conn, "scope-a", JOB_KNOWLEDGE_REFRESH, 1, json!({})).unwrap();
        enqueue(&conn, "scope-b", JOB_KNOWLEDGE_REFRESH, 1, json!({})).unwrap();
        let reports = tick_all(&mut conn, &policy()).unwrap();
        assert_eq!(reports.len(), 2);
        assert!(reports
            .iter()
            .all(|(_, report)| !report.skipped && report.ran.len() == 1));
        assert_eq!(pending_count(&conn, "scope-a").unwrap(), 0);
        assert_eq!(pending_count(&conn, "scope-b").unwrap(), 0);
    }
}
