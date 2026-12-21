//! EVO — the bounded, evidence-backed learning layer over the ARK kernel.
//!
//! EVO observes settled turns (episodes), clusters failures, proposes strategy
//! parameter mutations, replays stored episodes deterministically, and
//! promotes a candidate only when validated evidence clears a margin. Every
//! promotion and rollback is versioned in the registry and scoped to one
//! normalized project directory. EVO never dispatches tools and never
//! retrains a model; the runtime consumes only [`select_strategy`] and
//! [`guidance_for`] on the fast path and reports outcomes through
//! [`record_episode`] on the slow path.

use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rand::{Rng, SeedableRng};

pub mod benchmark;
pub mod classification;
pub mod diagnostics;
pub mod engine;
pub mod experiments;
pub mod genome;
pub mod lessons;
pub mod outcome;
pub mod pareto;
pub mod population;
pub mod proposals;
pub mod recovery;
pub mod selection;
pub mod skills;
pub mod store;
pub mod supervisor;
pub(crate) mod trace;

pub use engine::{builtin_genome, MIN_VALIDATED_EPISODES, PROMOTION_MARGIN, REGRESSION_MARGIN};
pub use genome::{
    ContextGenome, EvoGenome, ExecutionGenome, ModelRoutingGenome, PlanningGenome, RecoveryGenome,
    VerificationGenome,
};
pub use lessons::{list_lessons, EvoLesson};
pub use outcome::{
    derive_outcome, EpisodeOutcome, FailureCategory, OutcomeEvidence, OutcomeVerdict,
};
pub use skills::{list_skills, mine_skills, share_skill, EvoSkill};

use engine::{
    analyze_failures, builtin_spec, crossover_genomes, evaluate_fitness, is_validated_episode,
    meets_promotion_threshold, propose_mutations, should_auto_rollback, MAX_EPISODES_LOADED,
    MAX_GUIDANCE_CHARS,
};
use genome::{genome_guidance_hints, genome_summary_json, parse_genome_json_strict};

fn default_generation() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoStrategy {
    pub id: String,
    pub name: String,
    pub description: String,
    pub guidance: String,
    pub verify_before_done: bool,
    pub investigate_first: bool,
    pub max_continuation_nudges: u32,
    #[serde(default = "default_generation")]
    pub generation: i64,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub genome: EvoGenome,
    /// Curated lesson lines attached at selection time (never persisted).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lessons: Vec<String>,
    pub source: String,
    pub scope: String,
    pub status: String,
    pub version: i64,
    pub score: f64,
    pub trials: u32,
    pub wins: u32,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvoTurnSignal {
    pub success: bool,
    pub verified: bool,
    pub verification_failed: bool,
    pub files_changed: usize,
    pub tool_calls: u32,
    pub had_error: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoEpisode {
    pub id: String,
    pub thread_id: Option<String>,
    pub session_id: String,
    pub strategy_id: String,
    pub goal: String,
    pub context: String,
    pub success: bool,
    pub verified: bool,
    pub validated: bool,
    pub files_changed: usize,
    pub tool_calls: u32,
    pub had_error: bool,
    pub duration_ms: u64,
    pub evidence: String,
    pub created_at_ms: i64,
    /// Ground-truth outcome; may be revised by later independent evidence.
    #[serde(default)]
    pub outcome: EpisodeOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvoBenchmarkSummary {
    pub verdict: String,
    pub message: String,
    pub baseline_fitness: f64,
    pub candidate_fitness: f64,
    pub fitness_delta: f64,
    pub correctness_pass: bool,
    pub regression_pass: bool,
    pub scenarios: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoEvaluationReport {
    pub scope: String,
    pub baseline_strategy_id: String,
    pub baseline_name: String,
    pub baseline_fitness: f64,
    pub candidate_fitness: f64,
    pub fitness_delta: f64,
    pub replay_baseline_fitness: f64,
    pub replay_candidate_fitness: f64,
    pub benchmark_baseline_fitness: f64,
    pub benchmark_candidate_fitness: f64,
    pub correctness_pass: bool,
    pub regression_pass: bool,
    pub eligible: bool,
    pub verdict: String,
    pub message: String,
    pub episodes_considered: usize,
    pub validated_episodes: usize,
    pub scenarios: Vec<benchmark::EvoScenarioResult>,
    pub benchmark: EvoBenchmarkSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoReport {
    pub scope: String,
    pub baseline: Option<EvoStrategy>,
    pub promoted: Option<EvoStrategy>,
    pub rejected: Vec<String>,
    pub episodes_considered: usize,
    pub mutations: Vec<String>,
    pub auto_rolled_back: bool,
    pub message: String,
    #[serde(default)]
    pub benchmark: Option<EvoBenchmarkSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoStatus {
    pub scope: String,
    pub active: EvoStrategy,
    pub strategies: Vec<EvoStrategy>,
    pub validated_episodes: usize,
    pub total_episodes: usize,
    pub last_report: Option<String>,
    #[serde(default)]
    pub benchmark: Option<EvoBenchmarkSummary>,
    /// Exact guidance the runtime injects for the active strategy (including
    /// genome hints and attached lessons), so the panel can show what the
    /// model will actually receive on the next run.
    #[serde(default)]
    pub effective_guidance: String,
    /// Independent validated episodes required before a candidate may promote.
    #[serde(default)]
    pub min_validated_episodes: usize,
    /// Strategy that was active before the current one, when known.
    #[serde(default)]
    pub previous: Option<EvoStrategy>,
    /// Pending reviewable proposals for this scope.
    #[serde(default)]
    pub pending_proposals: usize,
}

/// One durable registry history entry for the EVO timeline. Derived from the
/// registry's `diff_json` so the UI does not need to parse raw SQL rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoHistoryEntry {
    pub id: String,
    pub scope: String,
    pub version: i64,
    pub verdict: String,
    pub strategy_id: String,
    pub strategy_name: String,
    pub previous_strategy_id: Option<String>,
    pub previous_strategy_name: Option<String>,
    pub reason: Option<String>,
    pub benchmark_verdict: Option<String>,
    pub benchmark_message: Option<String>,
    pub fitness_delta: Option<f64>,
    pub validated_episodes: Option<usize>,
    pub generation: Option<i64>,
    pub evidence_ids: Vec<String>,
    pub created_at_ms: i64,
    #[serde(default)]
    pub diff: serde_json::Value,
}

/// Bus event emitted when EVO produces a strategy report (promotion,
/// rejection, or auto-rollback) or an explicit rollback changes the active
/// strategy. Episode recording does not emit this event so settled runs stay
/// quiet unless they change (or evaluate) strategy state.
///
/// `event_bus::publish` rewrites dots to hyphens for the Tauri WebView wire
/// name, so the frontend listener receives `evo-strategy-updated` while the
/// canonical bus name (and `listen('evo.strategy.updated', ...)` on the
/// transport facade) is `evo.strategy.updated`.
pub const EVO_STRATEGY_UPDATED_EVENT: &str = "evo.strategy.updated";
/// WebView wire spelling of [`EVO_STRATEGY_UPDATED_EVENT`].
pub const EVO_STRATEGY_UPDATED_WIRE_EVENT: &str = "evo-strategy-updated";

/// Pure payload description for one `evo.strategy.updated` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvoStrategyUpdate {
    pub kind: String,
    pub strategy_id: Option<String>,
    pub strategy_name: Option<String>,
    pub previous_strategy_id: Option<String>,
    pub previous_strategy_name: Option<String>,
    pub generation: i64,
    pub bot_id: Option<String>,
    pub genome: Option<EvoGenome>,
    pub benchmark_verdict: Option<String>,
    pub benchmark_message: Option<String>,
    pub message: String,
    pub validated_episodes: usize,
    pub episodes_considered: usize,
    pub promoted_count: usize,
    pub rejected_count: usize,
}

/// Build the JSON payload for `evo.strategy.updated`. Pure and side-effect
/// free so tests can assert the wire shape without an initialized event bus.
pub fn strategy_update_payload(
    scope: &str,
    update: &EvoStrategyUpdate,
    timestamp_ms: i64,
) -> serde_json::Value {
    let genome = update.genome.as_ref().map(genome_summary_json);
    serde_json::json!({
        "scope": scope,
        "kind": &update.kind,
        "strategy_id": &update.strategy_id,
        "strategy_name": &update.strategy_name,
        "previous_strategy_id": &update.previous_strategy_id,
        "previous_strategy_name": &update.previous_strategy_name,
        "generation": update.generation,
        "bot_id": &update.bot_id,
        "genome": &genome,
        "genome_summary": &genome,
        "benchmark_verdict": &update.benchmark_verdict,
        "benchmark_message": &update.benchmark_message,
        "benchmark": {
            "verdict": &update.benchmark_verdict,
            "message": &update.benchmark_message,
        },
        "message": &update.message,
        "summary": &update.message,
        "validated_episodes": update.validated_episodes,
        "episodes_considered": update.episodes_considered,
        "promoted_count": update.promoted_count,
        "rejected_count": update.rejected_count,
        "timestamp_ms": timestamp_ms,
    })
}

fn update_for_report(
    kind: &str,
    strategy: Option<&EvoStrategy>,
    previous: Option<&EvoStrategy>,
    report: &EvoReport,
    validated_episodes: usize,
    promoted_count: usize,
) -> EvoStrategyUpdate {
    EvoStrategyUpdate {
        kind: kind.to_string(),
        strategy_id: strategy.map(|strategy| strategy.id.clone()),
        strategy_name: strategy.map(|strategy| strategy.name.clone()),
        previous_strategy_id: previous.map(|strategy| strategy.id.clone()),
        previous_strategy_name: previous.map(|strategy| strategy.name.clone()),
        generation: strategy.map(|strategy| strategy.generation).unwrap_or(1),
        bot_id: strategy.and_then(|strategy| strategy.bot_id.clone()),
        genome: strategy.map(|strategy| strategy.genome.clone()),
        benchmark_verdict: report
            .benchmark
            .as_ref()
            .map(|benchmark| benchmark.verdict.clone()),
        benchmark_message: report
            .benchmark
            .as_ref()
            .map(|benchmark| benchmark.message.clone()),
        message: report.message.clone(),
        validated_episodes,
        episodes_considered: report.episodes_considered,
        promoted_count,
        rejected_count: report.rejected.len(),
    }
}

fn publish_strategy_update(scope: &str, update: &EvoStrategyUpdate) {
    let payload = strategy_update_payload(scope, update, store::now_ms());
    crate::event_bus::publish(EVO_STRATEGY_UPDATED_EVENT, payload);
}

struct RollbackTransition {
    previous: EvoStrategy,
    validated_episodes: usize,
    episodes_considered: usize,
}

/// Process-global override for the global HARU DB path. Tauri commands set it
/// from the live `AppHandle` before calling the dir-only API; tests/headless
/// callers can override through `HARU_EVO_DB_PATH`.
static CONFIGURED_DB_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn set_db_path(path: PathBuf) {
    let slot = CONFIGURED_DB_PATH.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(path);
    }
}

fn default_global_db_path() -> PathBuf {
    #[cfg(any(test, debug_assertions))]
    if let Ok(path) = std::env::var("HARU_EVO_DB_PATH") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(test)]
    {
        return std::env::temp_dir().join(format!("haru-evo-test-{}.db", std::process::id()));
    }
    #[cfg(not(test))]
    {
        let base = dirs::data_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("com.aethlon.haru").join("global").join("haru.db")
    }
}

fn configured_db_path() -> PathBuf {
    if let Some(slot) = CONFIGURED_DB_PATH.get() {
        if let Ok(guard) = slot.lock() {
            if let Some(path) = guard.as_ref() {
                return path.clone();
            }
        }
    }
    default_global_db_path()
}

fn open_connection_at(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("evo create db directory: {e}"))?;
        }
    }
    let conn = Connection::open(path).map_err(|e| format!("evo open db: {e}"))?;
    conn.query_row("PRAGMA busy_timeout = 10000", [], |row| {
        row.get::<_, i64>(0)
    })
    .map_err(|e| format!("evo busy_timeout: {e}"))?;
    let _ = conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
        row.get::<_, String>(0)
    });
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(|e| format!("evo pragma synchronous: {e}"))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| format!("evo pragma foreign_keys: {e}"))?;
    store::ensure_schema(&conn)?;
    Ok(conn)
}

fn open_connection() -> Result<Connection, String> {
    open_connection_at(&configured_db_path())
}

/// Resolve the same global database used by `crate::db::get_global_db_connection`
/// and remember its path for the dir-only EVO API. Also initializes the shared
/// global schema through the normal DB entry point.
fn configure_from_app_handle(app_handle: &tauri::AppHandle) -> Result<(), String> {
    #[cfg(debug_assertions)]
    if std::env::var("HARU_EVO_DB_PATH").is_ok_and(|p| !p.trim().is_empty()) {
        let path = default_global_db_path();
        store::ensure_schema(&open_connection_at(&path)?)?;
        set_db_path(path);
        return Ok(());
    }
    let path = crate::db::get_global_db_path(app_handle)?;
    let conn = crate::db::get_global_db_connection(app_handle)?;
    store::ensure_schema(&conn)?;
    drop(conn);
    set_db_path(path);
    Ok(())
}

fn fallback_standard(scope: &str) -> EvoStrategy {
    let now = store::now_ms();
    let scope = store::normalize_scope(scope);
    let spec = builtin_spec("standard").expect("standard builtin must exist");
    EvoStrategy {
        id: store::builtin_strategy_id(&scope, "standard"),
        name: spec.name.to_string(),
        description: spec.description.to_string(),
        guidance: spec.guidance.to_string(),
        verify_before_done: spec.verify_before_done,
        investigate_first: spec.investigate_first,
        max_continuation_nudges: spec.max_continuation_nudges,
        generation: 1,
        bot_id: store::bot_id_from_scope(&scope),
        genome: builtin_genome("standard"),
        lessons: Vec::new(),
        source: "builtin".to_string(),
        scope,
        status: "active".to_string(),
        version: 1,
        score: 0.5,
        trials: 0,
        wins: 0,
        created_at_ms: now,
        updated_at_ms: now,
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Compact bounded guidance for prompt injection. Empty/unknown strategies fall
/// back to the standard built-in guidance. Structured genome hints (planning,
/// context, execution, recovery, verification, skills, model routing) are
/// appended; verification guidance only adjusts hints and never skips the
/// runtime's existing verification gates. Security, permissions, and runtime
/// limits remain outside the genome.
pub fn guidance_for(strategy: &EvoStrategy) -> String {
    let unknown = (strategy.id.trim().is_empty()
        && strategy.name.trim().is_empty()
        && strategy.description.trim().is_empty()
        && strategy.guidance.trim().is_empty())
        || strategy.name.eq_ignore_ascii_case("unknown")
        || strategy.id.eq_ignore_ascii_case("unknown");

    let standard = builtin_spec("standard").expect("standard builtin must exist");
    let standard_genome = builtin_genome("standard");
    let (name, description, body, verify, investigate, nudges, genome) = if unknown {
        (
            standard.name,
            standard.description,
            standard.guidance,
            standard.verify_before_done,
            standard.investigate_first,
            standard.max_continuation_nudges,
            standard_genome,
        )
    } else {
        let name = if strategy.name.trim().is_empty() {
            standard.name
        } else {
            strategy.name.trim()
        };
        let description = if strategy.description.trim().is_empty() {
            standard.description
        } else {
            strategy.description.trim()
        };
        let body = if strategy.guidance.trim().is_empty() {
            standard.guidance
        } else {
            strategy.guidance.trim()
        };
        (
            name,
            description,
            body,
            strategy.verify_before_done,
            strategy.investigate_first,
            strategy.max_continuation_nudges,
            strategy.genome.normalized(),
        )
    };

    let hints = genome_guidance_hints(&genome);
    let mut head = format!(
        "EVO strategy: {name} — {description}\nBehavior: verify_before_done={verify}; investigate_first={investigate}; max_continuation_nudges={nudges}."
    );
    if !strategy.lessons.is_empty() {
        head.push_str("\nLearned lessons (curated, cross-project):");
        for lesson in strategy
            .lessons
            .iter()
            .take(lessons::MAX_LESSONS_IN_GUIDANCE)
        {
            head.push_str("\n- ");
            head.push_str(&truncate_chars(lesson, MAX_LESSON_LINE_CHARS));
        }
    }
    // The prose body is last in the head: when the budget is tight, identity,
    // behavior flags and learned lessons matter more than boilerplate.
    head.push('\n');
    head.push_str(body);
    // The mandatory lines are never truncated: reserve them first and give the
    // remaining budget to lessons and genome hints.
    let mandatory = "\nVerification remains mandatory; security, permissions, and runtime limits remain outside the genome.\nCompletion is decided by concrete evidence and passing tests.";
    let hints_budget = MAX_GUIDANCE_CHARS
        .saturating_sub(mandatory.chars().count() + 1)
        .max(80);
    let tail = format!("{mandatory}\n{}", truncate_chars(&hints, hints_budget));
    let head_budget = MAX_GUIDANCE_CHARS.saturating_sub(tail.chars().count());
    let mut text = truncate_chars(&head, head_budget);
    text.push_str(&tail);
    text
}

/// One lesson line never consumes the whole guidance budget.
const MAX_LESSON_LINE_CHARS: usize = 200;

fn attach_lessons(
    conn: &Connection,
    scope: &str,
    model: Option<&str>,
    mut strategy: EvoStrategy,
) -> EvoStrategy {
    let mut attached: Vec<String> = Vec::new();
    match lessons::guidance_lessons_with_model(conn, scope, model, lessons::MAX_LESSONS_IN_GUIDANCE)
    {
        Ok(found) => attached.extend(found.iter().map(EvoLesson::guidance_line)),
        Err(error) => tracing::debug!(target: "haru::evo", %error, "lesson lookup skipped"),
    }
    // Curated lessons keep their slots; local failure checks fill what is left.
    for check in recovery::plan(
        &failure_focus_hints(conn, scope),
        strategy.max_continuation_nudges,
    )
    .checks
    {
        if attached.len() >= lessons::MAX_LESSONS_IN_GUIDANCE {
            break;
        }
        if !attached.contains(&check) {
            attached.push(check);
        }
    }
    attached.truncate(lessons::MAX_LESSONS_IN_GUIDANCE);
    strategy.lessons = attached;
    strategy
}

/// Verification focus derived from the most frequent verified failures in a
/// project. These are local, evidence-backed hints; they rank ahead of
/// cross-project lessons because they describe this codebase.
fn failure_focus_hints(conn: &Connection, scope: &str) -> Vec<(String, u32)> {
    match store::recent_failed_categories(conn, scope, 2) {
        Ok(rows) => rows,
        Err(error) => {
            tracing::debug!(target: "haru::evo", %error, "failure focus lookup skipped");
            Vec::new()
        }
    }
}

/// Continuation nudge limit for one run, raised by the project's verified
/// failure history. Never fails: on error the strategy's own limit is kept.
pub fn recovery_policy(dir: &str, base_nudges: u32) -> (u32, bool) {
    let result = (|| -> Result<(u32, bool), String> {
        let conn = open_connection()?;
        let scope = store::normalize_scope(dir);
        let plan = recovery::plan(&failure_focus_hints(&conn, &scope), base_nudges);
        Ok((
            recovery::nudge_limit(base_nudges, &plan),
            plan.approach_change,
        ))
    })();
    match result {
        Ok(limit) => limit,
        Err(error) => {
            tracing::debug!(target: "haru::evo", %error, "recovery plan skipped");
            (base_nudges.clamp(1, recovery::MAX_NUDGES_TOTAL), false)
        }
    }
}

fn select_strategy_scoped_conn(
    conn: &mut Connection,
    project_scope: &str,
    bot_id: Option<&str>,
    model: Option<&str>,
) -> Result<EvoStrategy, String> {
    let project_scope = store::normalize_scope(project_scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();

    if let Some(bot) = bot_id.map(str::trim).filter(|bot| !bot.is_empty()) {
        let bot_scope = store::strategy_scope_key(&project_scope, Some(bot));
        store::ensure_scope_seeded(conn, &bot_scope, now)?;
        if let Some(strategy) = store::try_active_strategy(conn, &bot_scope)? {
            return Ok(attach_lessons(conn, &bot_scope, model, strategy));
        }
        // Bot scope could not resolve an active strategy: fall through to the
        // project-scoped active strategy, then global.
    }

    if let Some(strategy) = store::try_active_strategy(conn, &project_scope)? {
        return Ok(attach_lessons(conn, &project_scope, model, strategy));
    }
    if project_scope != "global" {
        if let Some(strategy) = store::try_active_strategy(conn, "global")? {
            return Ok(attach_lessons(conn, "global", model, strategy));
        }
    }
    store::ensure_scope_seeded(conn, &project_scope, now)?;
    let strategy = store::get_active_strategy(conn, &project_scope)?;
    Ok(attach_lessons(conn, &project_scope, model, strategy))
}

fn select_strategy_conn(conn: &mut Connection, scope: &str) -> Result<EvoStrategy, String> {
    let scope = store::normalize_scope(scope);
    select_strategy_scoped_conn(conn, &scope, None, None)
}

/// Select the active strategy for a session. A Crew session's bot id is read
/// defensively from `haru_crew_tasks`; bot-specific active strategy wins, then
/// project-scoped active, then global. Non-crew sessions use project scope.
fn select_strategy_for_session_conn(
    conn: &mut Connection,
    dir: &str,
    session_id: &str,
) -> Result<EvoStrategy, String> {
    select_strategy_for_session_with_model_conn(conn, dir, session_id, None)
}

fn select_strategy_for_session_with_model_conn(
    conn: &mut Connection,
    dir: &str,
    session_id: &str,
    model: Option<&str>,
) -> Result<EvoStrategy, String> {
    select_strategy_for_session_context_conn(conn, dir, session_id, model, "", "")
}

/// Session selection with task text available to the contextual bandit.
fn select_strategy_for_session_context_conn(
    conn: &mut Connection,
    dir: &str,
    session_id: &str,
    model: Option<&str>,
    goal: &str,
    context: &str,
) -> Result<EvoStrategy, String> {
    let project_scope = store::normalize_scope(dir);
    store::ensure_schema(conn)?;
    let bot_id = store::lookup_session_bot_id(conn, session_id);
    let active = select_strategy_scoped_conn(conn, &project_scope, bot_id.as_deref(), model)?;
    let owner_scope = active.scope.clone();
    match maybe_explore_conn(
        conn,
        &owner_scope,
        Some(session_id),
        model,
        active.clone(),
        goal,
        context,
    ) {
        Ok(strategy) => Ok(strategy),
        Err(error) => {
            tracing::debug!(target:"haru::evo", %error, "bandit selection skipped");
            Ok(active)
        }
    }
}

/// Hard cap on episodes loaded for one bandit decision.
const BANDIT_EPISODE_LIMIT: usize = 200;

/// Choose this session's strategy: the incumbent, or a bounded canary when one
/// is live. Thompson decisions without a canary are logged only, and the
/// persisted active pointer is never moved here.
fn maybe_explore_conn(
    conn: &mut Connection,
    scope: &str,
    session_id: Option<&str>,
    model: Option<&str>,
    active: EvoStrategy,
    goal: &str,
    context: &str,
) -> Result<EvoStrategy, String> {
    let bucket = selection::task_bucket(goal, context);
    let episodes = judged(conn, scope, model)?;
    let strategies: Vec<EvoStrategy> = store::list_strategies_for_scope(conn, scope)?
        .into_iter()
        .filter(|strategy| matches!(strategy.status.as_str(), "active" | "candidate"))
        .collect();
    let records = selection::arm_records(&episodes, &strategies, bucket);
    let mut rng = rand::rngs::StdRng::from_entropy();
    let decision = selection::decide(&mut rng, &active.id, &records, bucket);
    let now = store::now_ms();
    let canary = live_canary_conn(conn, scope, &records, &active, now);
    if canary.is_none() {
        if let Some(target) = auto_canary_target(&decision, &records, &active.id) {
            // A scope-wide rollout cannot be authorized by one model's history.
            tracing::debug!(target: "haru::evo", strategy = %target, "shadow canary recommendation; explicit start required");
        }
    }
    let canary_hit = canary
        .as_ref()
        .is_some_and(|(_, fraction)| rng.gen::<f64>() < *fraction);
    let samples_json =
        serde_json::to_string(&decision.samples).unwrap_or_else(|_| "[]".to_string());
    store::insert_selection(
        conn,
        scope,
        session_id,
        bucket,
        &active.id,
        &decision.chosen,
        decision.explored,
        &samples_json,
        now,
    )?;
    if let (Some((strategy, _)), true) = (canary, canary_hit) {
        tracing::info!(target: "haru::evo", active = %active.name, canary = %strategy.name, "canary received this session");
        return Ok(attach_lessons(conn, scope, model, strategy));
    }
    Ok(active)
}

/// Longest a canary may keep receiving traffic before it is re-reviewed.
const CANARY_TTL_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// Maximum share of sessions a canary may receive.
pub const CANARY_MAX_FRACTION: f64 = 0.25;
/// Both arms need this many decisive runs before a canary starts itself.
pub const AUTO_CANARY_MIN_TRIALS: u32 = 2;
/// Posterior confidence required to start a canary automatically.
pub const AUTO_CANARY_CONFIDENCE: f64 = 0.80;

/// The challenger an automatic canary should receive traffic, if any: the
/// Thompson sample must favour it and its posterior must be clearly ahead of
/// the incumbent. Pure, so the policy is testable without randomness.
fn auto_canary_target(
    decision: &selection::Decision,
    records: &[selection::ArmRecord],
    active_id: &str,
) -> Option<String> {
    if !decision.explored || decision.chosen == active_id {
        return None;
    }
    let target = records
        .iter()
        .find(|record| record.strategy_id == decision.chosen)?;
    let active = records
        .iter()
        .find(|record| record.strategy_id == active_id)?;
    if target.trials < AUTO_CANARY_MIN_TRIALS || active.trials < AUTO_CANARY_MIN_TRIALS {
        return None;
    }
    (selection::probability_better(target.wins, target.trials, active.wins, active.trials)
        >= AUTO_CANARY_CONFIDENCE)
        .then(|| target.strategy_id.clone())
}

/// Resolve the live canary for a scope. Expired canaries, canaries whose arm
/// left the candidate/active set, and canaries that are now credibly worse than
/// the incumbent are cleared lazily - no background job is needed.
fn live_canary_conn(
    conn: &Connection,
    scope: &str,
    records: &[selection::ArmRecord],
    active: &EvoStrategy,
    now: i64,
) -> Option<(EvoStrategy, f64)> {
    let canary = store::get_canary(conn, scope).ok()??;
    if canary.started_at_ms > now
        || now.saturating_sub(canary.started_at_ms) >= CANARY_TTL_MS
        || !(0.05..=CANARY_MAX_FRACTION).contains(&canary.fraction)
    {
        let _ = store::clear_canary(conn, scope);
        return None;
    }
    let Some(strategy) = store::get_strategy(conn, &canary.strategy_id, scope).ok()? else {
        let _ = store::clear_canary(conn, scope);
        return None;
    };
    if strategy.status != "candidate" || strategy.id == active.id {
        let _ = store::clear_canary(conn, scope);
        return None;
    }
    let find = |id: &str| records.iter().find(|record| record.strategy_id == id);
    if let (Some(target), Some(incumbent)) = (find(&strategy.id), find(&active.id)) {
        if target.trials >= selection::MIN_CONFIDENCE_TRIALS
            && selection::probability_better(
                target.wins,
                target.trials,
                incumbent.wins,
                incumbent.trials,
            ) < 0.10
        {
            tracing::info!(target: "haru::evo", canary = %strategy.name, "canary stopped: credibly worse than the incumbent");
            let _ = store::clear_canary(conn, scope);
            return None;
        }
    }
    Some((strategy, canary.fraction))
}

// A retry or multiple checks of one session must not multiply its weight.
fn judged(conn: &Connection, scope: &str, model: Option<&str>) -> Result<Vec<EvoEpisode>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT episode_id FROM haru_evo_outcomes
        WHERE scope=?1 GROUP BY episode_id
        HAVING (?2 IS NULL OR (MIN(model)=?2 AND MAX(model)=?2))
        AND SUM(verdict IN ('passed','failed','timeout','user_corrected'))>0
        ORDER BY MAX(created_at_ms) DESC, episode_id LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map(
            rusqlite::params![
                scope,
                model.map(outcome::sanitize_model),
                MAX_EPISODES_LOADED as i64
            ],
            |row| row.get::<_, String>(0),
        )
        .map_err(|e| e.to_string())?
        .collect::<Result<std::collections::HashSet<_>, _>>()
        .map_err(|e| e.to_string())?;
    let mut sessions = std::collections::HashSet::new();
    Ok(
        store::list_episodes_for_scope(conn, scope, MAX_EPISODES_LOADED)?
            .into_iter()
            .filter(|e| {
                ids.contains(&e.id)
                    && engine::counts_for_fitness(e)
                    && sessions.insert(e.session_id.clone())
            })
            .take(BANDIT_EPISODE_LIMIT)
            .collect(),
    )
}

/// Fast loop: return the active strategy for this scope. Never fails; seeds the
/// built-ins/default standard on error.
pub fn select_strategy(dir: &str, _goal: &str, _context: &str) -> EvoStrategy {
    let scope = store::normalize_scope(dir);
    let result = (|| -> Result<EvoStrategy, String> {
        let mut conn = open_connection()?;
        select_strategy_conn(&mut conn, &scope)
    })();
    match result {
        Ok(strategy) => strategy,
        Err(err) => {
            tracing::warn!(target: "haru::evo", "select_strategy fell back to standard: {}", err);
            fallback_standard(&scope)
        }
    }
}

/// Fast loop for Crew-aware runs: prefer the bot-specific active strategy for
/// a Crew session, otherwise fall back to project scope. Never fails; falls
/// back to the standard genome on error.
pub fn select_strategy_for_session(
    dir: &str,
    session_id: &str,
    _goal: &str,
    _context: &str,
) -> EvoStrategy {
    select_strategy_for_session_with_model(dir, session_id, None)
}

/// Like [`select_strategy_for_session`], and also attaches model-scoped
/// lessons when the run's resolved model is known.
pub fn select_strategy_for_session_with_model(
    dir: &str,
    session_id: &str,
    model: Option<&str>,
) -> EvoStrategy {
    let scope = store::normalize_scope(dir);
    let result = (|| -> Result<EvoStrategy, String> {
        let mut conn = open_connection()?;
        select_strategy_for_session_with_model_conn(&mut conn, &scope, session_id, model)
    })();
    match result {
        Ok(strategy) => strategy,
        Err(err) => {
            tracing::warn!(
                target: "haru::evo",
                "select_strategy_for_session fell back to standard: {}",
                err
            );
            fallback_standard(&scope)
        }
    }
}

/// Like [`select_strategy_for_session_with_model`], and also lets contextual
/// Thompson sampling use the task goal and intent. Never fails; falls back to
/// the standard genome on error.
pub fn select_strategy_for_session_with_context(
    dir: &str,
    session_id: &str,
    model: Option<&str>,
    goal: &str,
    context: &str,
) -> EvoStrategy {
    let scope = store::normalize_scope(dir);
    let result = (|| -> Result<EvoStrategy, String> {
        let mut conn = open_connection()?;
        select_strategy_for_session_context_conn(
            &mut conn, &scope, session_id, model, goal, context,
        )
    })();
    match result {
        Ok(strategy) => strategy,
        Err(err) => {
            tracing::warn!(
                target: "haru::evo",
                "select_strategy_for_session_with_context fell back to standard: {}",
                err
            );
            fallback_standard(&scope)
        }
    }
}

fn record_episode_conn(
    conn: &mut Connection,
    scope: &str,
    thread_id: Option<&str>,
    session_id: &str,
    strategy_id: &str,
    goal: &str,
    context: &str,
    signal: &EvoTurnSignal,
    evidence: &str,
) -> Result<EvoEpisode, String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();

    if evidence.trim().is_empty() {
        return Err("EVO episode evidence must not be empty".to_string());
    }

    // Resolve the strategy: same project scope first, then a bot scope that
    // belongs to this project. Unknown or cross-project strategy ids attach to
    // this scope's standard strategy rather than leaking provenance.
    let bot_prefix = format!("{scope}{}", store::SCOPE_BOT_SEPARATOR);
    let requested = if strategy_id.trim().is_empty() {
        None
    } else {
        match store::get_strategy(conn, strategy_id, &scope)? {
            Some(strategy) => Some(strategy),
            None => store::get_strategy_any_scope(conn, strategy_id)?
                .filter(|strategy| strategy.scope.starts_with(&bot_prefix)),
        }
    };
    let (strategy, effective_scope) = match requested {
        Some(strategy) => {
            let effective_scope = strategy.scope.clone();
            store::ensure_scope_seeded(conn, &effective_scope, now)?;
            (strategy, effective_scope)
        }
        None => {
            store::ensure_scope_seeded(conn, &scope, now)?;
            let standard = store::ensure_standard_strategy(conn, &scope, now)?;
            (standard, scope.clone())
        }
    };

    let validated = signal.success
        && signal.verified
        && !signal.verification_failed
        && !evidence.trim().is_empty();
    let episode = EvoEpisode {
        id: uuid::Uuid::new_v4().to_string(),
        thread_id: thread_id.map(|value| value.to_string()),
        session_id: session_id.to_string(),
        strategy_id: strategy.id.clone(),
        goal: goal.to_string(),
        context: context.to_string(),
        success: signal.success,
        verified: signal.verified,
        validated,
        files_changed: signal.files_changed,
        tool_calls: signal.tool_calls,
        had_error: signal.had_error,
        duration_ms: signal.duration_ms,
        evidence: evidence.to_string(),
        created_at_ms: now,
        outcome: if validated {
            EpisodeOutcome::VerifiedSuccess
        } else {
            EpisodeOutcome::Unverified
        },
    };

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("evo episode transaction: {e}"))?;
    let stored = store::upsert_episode(&tx, &episode)?;
    let pruned = store::prune_scope_episodes(&tx, &effective_scope)?;
    if pruned > 0 {
        store::recompute_scope_stats(&tx, &effective_scope, now)?;
    } else {
        store::recompute_strategy_stats(&tx, &strategy.id, now)?;
    }
    tx.commit()
        .map_err(|e| format!("evo episode commit: {e}"))?;
    Ok(stored)
}

/// Slow-loop observation entry point: store one settled turn's outcome and
/// update the strategy's smoothed win rate. Evidence is mandatory.
pub fn record_episode(
    dir: &str,
    thread_id: Option<&str>,
    session_id: &str,
    strategy_id: &str,
    goal: &str,
    context: &str,
    signal: &EvoTurnSignal,
    evidence: &str,
) -> Result<EvoEpisode, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    record_episode_conn(
        &mut conn,
        &scope,
        thread_id,
        session_id,
        strategy_id,
        goal,
        context,
        signal,
        evidence,
    )
}

/// Apply one independent observation to the episode of a session.
///
/// Evidence is idempotent by `evidence.key`, may arrive long after the run
/// settled, and can only strengthen a negative outcome. Returns `None` when
/// the session has no recorded episode: EVO never invents an episode from
/// evidence alone.
fn apply_outcome_evidence_conn(
    conn: &mut Connection,
    dir: &str,
    session_id: &str,
    evidence: &OutcomeEvidence,
) -> Result<Option<EvoEpisode>, String> {
    let scope = store::normalize_scope(dir);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("evo outcome transaction: {e}"))?;
    let Some(existing) = store::latest_episode_for_session(&tx, session_id)? else {
        return Ok(None);
    };
    let owner = store::get_strategy_any_scope(&tx, &existing.strategy_id)?
        .ok_or("missing EVO strategy")?
        .scope;
    if scope != owner && scope != store::project_scope_of(&owner) {
        return Err("EVO session belongs to another project".into());
    }
    let scope = owner;
    let category = evidence.category.unwrap_or_else(|| {
        FailureCategory::infer(&format!("{} {}", existing.goal, existing.context))
    });
    // The prior outcome is only a "verified" prior if independent evidence
    // established it; a self-reported success that later fails is a false
    // completion. Read under the same lock as the evidence insert.
    let prior = if existing.outcome == EpisodeOutcome::VerifiedSuccess
        && !store::has_passed_outcome(&tx, &existing.id)?
    {
        EpisodeOutcome::Unverified
    } else {
        existing.outcome
    };

    let inserted = store::insert_outcome_evidence(
        &tx,
        &uuid::Uuid::new_v4().to_string(),
        &existing.id,
        &scope,
        &evidence.key,
        evidence.verdict.as_str(),
        Some(category.as_str()),
        &evidence.model,
        &evidence.detail,
        now,
    )?;
    if !inserted {
        // Same evidence delivered twice: never double-count.
        tx.commit()
            .map_err(|e| format!("evo outcome commit: {e}"))?;
        return store::get_episode(conn, &existing.id);
    }
    let outcome = derive_outcome(existing.success, prior, evidence.verdict);
    store::apply_episode_outcome(&tx, &existing.id, outcome, now)?;
    store::recompute_strategy_stats(&tx, &existing.strategy_id, now)?;
    tx.commit()
        .map_err(|e| format!("evo outcome commit: {e}"))?;

    // Learning is best-effort after the evidence is durable.
    if let Err(error) = lessons::extract_for_scope(conn, &scope, now) {
        tracing::warn!(target: "haru::evo", %error, "lesson extraction skipped");
    }
    if let Err(error) = lessons::promote_cross_project(conn, now) {
        tracing::warn!(target: "haru::evo", %error, "lesson promotion skipped");
    }
    // The supervisor is queued after the evidence is durable. It is bounded,
    // deterministic and best-effort: a failure never revises the outcome.
    if let Err(error) = supervisor::enqueue_for_episode(conn, &scope, &existing.id) {
        tracing::warn!(target: "haru::evo", %error, "supervisor enqueue skipped");
    }
    if let Err(error) = supervisor::enqueue(
        conn,
        &scope,
        supervisor::JOB_POPULATION,
        3,
        serde_json::json!({}),
    ) {
        tracing::warn!(target: "haru::evo", %error, "population refresh skipped");
    }
    store::get_episode(conn, &existing.id)
}

/// Slow-loop ground-truth entry point. Independent checks call this with a
/// stable key so late or repeated delivery is safe.
pub fn record_outcome_evidence(
    dir: &str,
    session_id: &str,
    evidence: OutcomeEvidence,
) -> Result<Option<EvoEpisode>, String> {
    let evidence = evidence.sanitized()?;
    let category = evidence.category;
    let mut conn = open_connection()?;
    if let Some(category) = category {
        let scope = store::normalize_scope(dir);
        if let Err(error) =
            classification::attach_category(&conn, &scope, session_id, category.as_str())
        {
            tracing::warn!(target: "haru::evo", %error, "classification category skipped");
        }
    }
    apply_outcome_evidence_conn(&mut conn, dir, session_id, &evidence)
}

fn strategy_summary_json(strategy: &EvoStrategy) -> serde_json::Value {
    serde_json::json!({
        "id": strategy.id,
        "name": strategy.name,
        "version": strategy.version,
        "status": strategy.status,
        "generation": strategy.generation,
        "bot_id": strategy.bot_id,
        "verify_before_done": strategy.verify_before_done,
        "investigate_first": strategy.investigate_first,
        "max_continuation_nudges": strategy.max_continuation_nudges,
        "genome": genome_summary_json(&strategy.genome),
        "score": strategy.score,
        "trials": strategy.trials,
        "wins": strategy.wins,
    })
}

fn evidence_json(ids: &[String]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string())
}

fn benchmark_summary_from(
    comparison: &benchmark::EvoBenchmarkComparison,
    verdict: &str,
    message: String,
) -> EvoBenchmarkSummary {
    EvoBenchmarkSummary {
        verdict: verdict.to_string(),
        message,
        baseline_fitness: comparison.baseline_fitness,
        candidate_fitness: comparison.candidate_fitness,
        fitness_delta: comparison.fitness_delta,
        correctness_pass: comparison.correctness_pass,
        regression_pass: comparison.regression_pass,
        scenarios: comparison.scenarios.len(),
    }
}

fn evolve_conn_with_update(
    conn: &mut Connection,
    scope: &str,
) -> Result<(EvoReport, EvoStrategyUpdate), String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;

    let active_before = store::get_active_strategy(conn, &scope)?;
    let mut episodes = store::list_episodes_for_scope(conn, &scope, MAX_EPISODES_LOADED)?;
    episodes.reverse(); // deterministic chronological replay order
    let episodes_considered = episodes.len();
    let validated_ids: Vec<String> = episodes
        .iter()
        .filter(|episode| is_validated_episode(episode))
        .map(|episode| episode.id.clone())
        .collect();
    let validated_count = validated_ids.len();
    let all_ids: Vec<String> = episodes.iter().map(|episode| episode.id.clone()).collect();

    // Mine bounded, evidence-backed skills from validated episodes during every
    // evolve pass (all return paths below benefit).
    let _ = skills::mine_skills_for_scope(conn, &scope, &episodes, &active_before, now)?;
    let mined_lessons = lessons::extract_for_scope(conn, &scope, now)?;
    let promoted_lessons = lessons::promote_cross_project(conn, now)?;

    let failure_clusters = analyze_failures(&episodes);
    let failure_proposals: Vec<String> = failure_clusters
        .iter()
        .map(|cluster| cluster.proposal.clone())
        .collect();
    let baseline_replay = evaluate_fitness(&active_before, &episodes);
    let baseline_bench = benchmark::compare_genomes(&active_before.genome, &active_before.genome);
    let baseline_combined =
        benchmark::combined_fitness(baseline_replay.score, baseline_bench.baseline_fitness);

    // Regression auto-rollback: if the current active strategy was promoted
    // over a previous baseline and has since degraded (empirical score or
    // replay fitness past the margin with enough trials), restore the previous
    // baseline before proposing anything new.
    let active_row = store::get_active_row(conn, &scope)?;
    let previous_strategy = match active_row
        .as_ref()
        .and_then(|(_, previous)| previous.clone())
    {
        Some(previous_id) if previous_id != active_before.id => {
            store::get_strategy(conn, &previous_id, &scope)?
        }
        _ => None,
    };
    if let Some(previous) = previous_strategy {
        let previous_replay = evaluate_fitness(&previous, &episodes);
        let previous_bench = benchmark::compare_genomes(&previous.genome, &previous.genome);
        let previous_combined =
            benchmark::combined_fitness(previous_replay.score, previous_bench.baseline_fitness);
        if should_auto_rollback(
            &active_before,
            &previous,
            baseline_replay.score,
            previous_replay.score,
            validated_count,
        ) {
            let mut mutations = failure_proposals.clone();
            mutations.push(format!(
                "auto-rollback: active '{}' degraded vs previous '{}' (score {:.4} vs {:.4}, replay {:.4} vs {:.4})",
                active_before.name,
                previous.name,
                active_before.score,
                previous.score,
                baseline_replay.score,
                previous_replay.score
            ));
            let message = format!(
                "auto-rolled back from '{}' to '{}': active score/fitness degraded past margin {:.2} after {} trial(s)",
                active_before.name, previous.name, REGRESSION_MARGIN, active_before.trials
            );
            let evidence_ids = if validated_ids.is_empty() {
                &all_ids
            } else {
                &validated_ids
            };
            let diff_json = serde_json::json!({
                "from": strategy_summary_json(&active_before),
                "to": strategy_summary_json(&previous),
                "reason": "active strategy degraded versus previous baseline",
                "active_score": active_before.score,
                "previous_score": previous.score,
                "active_fitness": baseline_replay.score,
                "previous_fitness": previous_replay.score,
                "active_combined_fitness": baseline_combined,
                "previous_combined_fitness": previous_combined,
                "margin": REGRESSION_MARGIN,
            })
            .to_string();

            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| format!("evo auto-rollback transaction: {e}"))?;
            store::set_strategy_status(&tx, &active_before.id, &scope, "retired", now)?;
            store::set_strategy_status(&tx, &previous.id, &scope, "active", now)?;
            store::update_active_row(&tx, &scope, &previous.id, None, now)?;
            store::insert_registry_row(
                &tx,
                &scope,
                &previous.id,
                Some(&active_before.id),
                &diff_json,
                &evidence_json(evidence_ids),
                "auto_rollback",
                now,
            )?;
            store::set_last_report(&tx, &scope, &message, now)?;
            tx.commit()
                .map_err(|e| format!("evo auto-rollback commit: {e}"))?;

            let restored = store::get_strategy(conn, &previous.id, &scope)?.unwrap_or(previous);
            let report = EvoReport {
                scope,
                baseline: Some(restored),
                promoted: None,
                rejected: Vec::new(),
                episodes_considered,
                mutations,
                auto_rolled_back: true,
                message,
                benchmark: None,
            };
            let update = update_for_report(
                "auto_rollback",
                report.baseline.as_ref(),
                Some(&active_before),
                &report,
                validated_count,
                0,
            );
            return Ok((report, update));
        }
    }

    let specs = propose_mutations(&active_before, &failure_clusters);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("evo evolve transaction: {e}"))?;

    let mut mutations = failure_proposals.clone();
    if mined_lessons > 0 {
        mutations.push(format!(
            "mined {mined_lessons} lesson(s) from ground-truth failure outcomes"
        ));
    }
    if promoted_lessons > 0 {
        mutations.push(format!(
            "promoted {promoted_lessons} lesson(s) to the global scope"
        ));
    }
    let mut candidates: Vec<EvoStrategy> = Vec::new();
    for spec in specs {
        let reason = spec.reason.clone();
        match store::resolve_or_create_candidate(&tx, &scope, &spec, &active_before, now)? {
            Some(candidate) => {
                mutations.push(format!(
                    "propose '{}' v{} [{}] (verify_before_done={}, investigate_first={}, max_continuation_nudges={}, planning={}, verification={}, recovery_retries={}) — {}",
                    candidate.name,
                    candidate.version,
                    candidate.source,
                    candidate.verify_before_done,
                    candidate.investigate_first,
                    candidate.max_continuation_nudges,
                    candidate.genome.planning.strategy,
                    candidate.genome.verification.strategy,
                    candidate.genome.recovery.max_retries,
                    reason
                ));
                candidates.push(candidate);
            }
            None => {
                mutations.push(format!(
                    "skip proposal '{}' — strategy cap reached or identical to active baseline",
                    spec.name
                ));
            }
        }
    }

    let evidence_ids = if validated_ids.is_empty() {
        &all_ids
    } else {
        &validated_ids
    };

    if validated_count < MIN_VALIDATED_EPISODES {
        let reason =
            format!("insufficient validated episodes ({validated_count}/{MIN_VALIDATED_EPISODES})");
        let mut rejected = Vec::new();
        for candidate in &candidates {
            rejected.push(format!("{}: {}", candidate.name, reason));
            let diff_json = serde_json::json!({
                "baseline": strategy_summary_json(&active_before),
                "candidate": strategy_summary_json(candidate),
                "baseline_fitness": baseline_combined,
                "candidate_fitness": 0.0,
                "baseline_replay_fitness": baseline_replay.score,
                "baseline_benchmark_fitness": baseline_bench.baseline_fitness,
                "reason": reason,
            })
            .to_string();
            store::insert_registry_row(
                &tx,
                &scope,
                &candidate.id,
                Some(&active_before.id),
                &diff_json,
                &evidence_json(evidence_ids),
                "rejected",
                now,
            )?;
        }
        let message = format!(
            "no promotion: {validated_count} validated episode(s) < required {MIN_VALIDATED_EPISODES}; active strategy '{}' kept",
            active_before.name
        );
        store::set_last_report(&tx, &scope, &message, now)?;
        tx.commit().map_err(|e| format!("evo evolve commit: {e}"))?;
        let report = EvoReport {
            scope,
            baseline: Some(active_before),
            promoted: None,
            rejected,
            episodes_considered,
            mutations,
            auto_rolled_back: false,
            message,
            benchmark: None,
        };
        let update = update_for_report(
            "rejected",
            report.baseline.as_ref(),
            None,
            &report,
            validated_count,
            0,
        );
        return Ok((report, update));
    }

    struct Evaluated {
        strategy: EvoStrategy,
        replay_fitness: f64,
        benchmark: benchmark::EvoBenchmarkComparison,
        combined_fitness: f64,
        eligible: bool,
    }
    let mut evaluated: Vec<Evaluated> = Vec::new();
    let observed = judged(&tx, &scope, None)?;
    for candidate in &candidates {
        let replay = evaluate_fitness(candidate, &episodes);
        let bench = benchmark::compare_genomes(&active_before.genome, &candidate.genome);
        let combined = benchmark::combined_fitness(replay.score, bench.candidate_fitness);
        let arms =
            selection::arm_records(&observed, &[candidate.clone(), active_before.clone()], "");
        let eligible = selection::meets_bayes_promotion(
            arms[0].wins,
            arms[0].trials,
            arms[1].wins,
            arms[1].trials,
        ) && meets_promotion_threshold(validated_count, baseline_combined, combined)
            && bench.correctness_pass
            && bench.regression_pass;
        evaluated.push(Evaluated {
            strategy: candidate.clone(),
            replay_fitness: replay.score,
            benchmark: bench,
            combined_fitness: combined,
            eligible,
        });
    }

    let mut best_idx: Option<usize> = None;
    for (idx, item) in evaluated.iter().enumerate() {
        if !item.eligible {
            continue;
        }
        match best_idx {
            None => best_idx = Some(idx),
            Some(current_idx) => {
                let current = &evaluated[current_idx];
                let better = item.combined_fitness > current.combined_fitness + 1e-12
                    || ((item.combined_fitness - current.combined_fitness).abs() <= 1e-12
                        && (item.strategy.name.as_str(), item.strategy.id.as_str())
                            < (current.strategy.name.as_str(), current.strategy.id.as_str()));
                if better {
                    best_idx = Some(idx);
                }
            }
        }
    }

    if let Some(best) = best_idx {
        let winner = evaluated[best].strategy.clone();
        let winner_fitness = evaluated[best].combined_fitness;
        let winner_replay = evaluated[best].replay_fitness;
        let winner_benchmark = evaluated[best].benchmark.clone();
        let winner_generation = active_before.generation.max(1) + 1;
        let mut rejected = Vec::new();
        for (idx, item) in evaluated.iter().enumerate() {
            if idx == best {
                continue;
            }
            let reason = if item.eligible {
                format!(
                    "lower fitness than promoted candidate ({:.4} vs {:.4})",
                    item.combined_fitness, winner_fitness
                )
            } else if !item.benchmark.regression_pass {
                format!(
                    "benchmark regression (fitness {:.4} vs {:.4})",
                    item.benchmark.candidate_fitness, item.benchmark.baseline_fitness
                )
            } else if !item.benchmark.correctness_pass {
                format!(
                    "benchmark correctness failed ({:.4})",
                    item.benchmark.candidate_correctness
                )
            } else {
                format!(
                    "fitness {:.4} did not beat baseline {:.4} by margin {:.2}",
                    item.combined_fitness, baseline_combined, PROMOTION_MARGIN
                )
            };
            rejected.push(format!("{}: {}", item.strategy.name, reason));
            let verdict = if !item.benchmark.regression_pass {
                "regressed"
            } else {
                "rejected"
            };
            let summary =
                benchmark_summary_from(&item.benchmark, verdict, item.benchmark.message.clone());
            let diff_json = serde_json::json!({
                "baseline": strategy_summary_json(&active_before),
                "candidate": strategy_summary_json(&item.strategy),
                "baseline_fitness": baseline_combined,
                "candidate_fitness": item.combined_fitness,
                "baseline_replay_fitness": baseline_replay.score,
                "candidate_replay_fitness": item.replay_fitness,
                "baseline_benchmark_fitness": item.benchmark.baseline_fitness,
                "candidate_benchmark_fitness": item.benchmark.candidate_fitness,
                "margin": PROMOTION_MARGIN,
                "reason": reason,
                "benchmark": &summary,
                "benchmark_scenarios": &item.benchmark.scenarios,
            })
            .to_string();
            store::insert_registry_row(
                &tx,
                &scope,
                &item.strategy.id,
                Some(&active_before.id),
                &diff_json,
                &evidence_json(&validated_ids),
                "rejected",
                now,
            )?;
        }

        if active_before.id != winner.id {
            store::set_strategy_status(&tx, &active_before.id, &scope, "retired", now)?;
        }
        store::promote_strategy(&tx, &winner.id, &scope, winner_generation, now)?;
        store::update_active_row(&tx, &scope, &winner.id, Some(&active_before.id), now)?;
        let winner_summary = benchmark_summary_from(
            &winner_benchmark,
            "promoted",
            format!(
                "{}; combined fitness {:.4} vs {:.4}",
                winner_benchmark.message, winner_fitness, baseline_combined
            ),
        );
        let diff_json = serde_json::json!({
            "baseline": strategy_summary_json(&active_before),
            "candidate": strategy_summary_json(&winner),
            "baseline_fitness": baseline_combined,
            "candidate_fitness": winner_fitness,
            "baseline_replay_fitness": baseline_replay.score,
            "candidate_replay_fitness": winner_replay,
            "baseline_benchmark_fitness": winner_benchmark.baseline_fitness,
            "candidate_benchmark_fitness": winner_benchmark.candidate_fitness,
            "margin": PROMOTION_MARGIN,
            "validated_episodes": validated_count,
            "generation": winner_generation,
            "benchmark": &winner_summary,
            "benchmark_scenarios": &winner_benchmark.scenarios,
        })
        .to_string();
        store::insert_registry_row(
            &tx,
            &scope,
            &winner.id,
            Some(&active_before.id),
            &diff_json,
            &evidence_json(&validated_ids),
            "promoted",
            now,
        )?;
        let message = format!(
            "promoted '{}' over '{}' (fitness {:.4} vs {:.4}, replay {:.4} vs {:.4}, benchmark {:.4} vs {:.4}, {} validated episode(s))",
            winner.name,
            active_before.name,
            winner_fitness,
            baseline_combined,
            winner_replay,
            baseline_replay.score,
            winner_benchmark.candidate_fitness,
            winner_benchmark.baseline_fitness,
            validated_count
        );
        store::set_last_report(&tx, &scope, &message, now)?;
        tx.commit().map_err(|e| format!("evo evolve commit: {e}"))?;

        let promoted = store::get_strategy(conn, &winner.id, &scope)?.unwrap_or(winner);
        let report = EvoReport {
            scope,
            baseline: Some(active_before),
            promoted: Some(promoted),
            rejected,
            episodes_considered,
            mutations,
            auto_rolled_back: false,
            message,
            benchmark: Some(winner_summary),
        };
        let update = update_for_report(
            "promoted",
            report.promoted.as_ref(),
            report.baseline.as_ref(),
            &report,
            validated_count,
            1,
        );
        return Ok((report, update));
    }

    let mut rejected = Vec::new();
    for item in &evaluated {
        let reason = if !item.benchmark.regression_pass {
            format!(
                "benchmark regression (fitness {:.4} vs {:.4})",
                item.benchmark.candidate_fitness, item.benchmark.baseline_fitness
            )
        } else if !item.benchmark.correctness_pass {
            format!(
                "benchmark correctness failed ({:.4})",
                item.benchmark.candidate_correctness
            )
        } else {
            format!(
                "fitness {:.4} did not beat baseline {:.4} by margin {:.2}",
                item.combined_fitness, baseline_combined, PROMOTION_MARGIN
            )
        };
        rejected.push(format!("{}: {}", item.strategy.name, reason));
        let verdict = if !item.benchmark.regression_pass {
            "regressed"
        } else {
            "rejected"
        };
        let summary =
            benchmark_summary_from(&item.benchmark, verdict, item.benchmark.message.clone());
        let diff_json = serde_json::json!({
            "baseline": strategy_summary_json(&active_before),
            "candidate": strategy_summary_json(&item.strategy),
            "baseline_fitness": baseline_combined,
            "candidate_fitness": item.combined_fitness,
            "baseline_replay_fitness": baseline_replay.score,
            "candidate_replay_fitness": item.replay_fitness,
            "baseline_benchmark_fitness": item.benchmark.baseline_fitness,
            "candidate_benchmark_fitness": item.benchmark.candidate_fitness,
            "margin": PROMOTION_MARGIN,
            "reason": reason,
            "benchmark": &summary,
            "benchmark_scenarios": &item.benchmark.scenarios,
        })
        .to_string();
        store::insert_registry_row(
            &tx,
            &scope,
            &item.strategy.id,
            Some(&active_before.id),
            &diff_json,
            &evidence_json(&validated_ids),
            "rejected",
            now,
        )?;
    }
    let report_benchmark = evaluated
        .iter()
        .max_by(|a, b| {
            a.combined_fitness
                .partial_cmp(&b.combined_fitness)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.strategy.name.cmp(&a.strategy.name))
        })
        .map(|item| {
            let verdict = if !item.benchmark.regression_pass {
                "regressed"
            } else {
                "rejected"
            };
            benchmark_summary_from(&item.benchmark, verdict, item.benchmark.message.clone())
        });
    let message = format!(
        "no candidate beat baseline '{}' (fitness {:.4}) by margin {:.2}; active strategy kept",
        active_before.name, baseline_combined, PROMOTION_MARGIN
    );
    store::set_last_report(&tx, &scope, &message, now)?;
    tx.commit().map_err(|e| format!("evo evolve commit: {e}"))?;
    let report = EvoReport {
        scope,
        baseline: Some(active_before),
        promoted: None,
        rejected,
        episodes_considered,
        mutations,
        auto_rolled_back: false,
        message,
        benchmark: report_benchmark,
    };
    let update = update_for_report(
        "rejected",
        report.baseline.as_ref(),
        None,
        &report,
        validated_count,
        0,
    );
    Ok((report, update))
}

#[cfg(test)]
fn evolve_conn(conn: &mut Connection, scope: &str) -> Result<EvoReport, String> {
    evolve_conn_with_update(conn, scope).map(|(report, _)| report)
}

/// Slow loop: analyze failures, propose bounded candidates, replay stored
/// episodes deterministically, evaluate candidate genomes on the deterministic
/// benchmark suite, mine skills, and promote or reject with registry evidence.
/// Evolves the project scope plus any per-Crew bot scopes belonging to it.
/// Emits one `evo.strategy.updated` event per evolved scope.
pub fn evolve(dir: &str) -> Result<EvoReport, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    store::ensure_schema(&conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(&mut conn, &scope, now)?;
    let scopes = store::list_evolvable_scopes(&conn, &scope)?;
    let mut project_report: Option<EvoReport> = None;
    for current in scopes {
        let (report, update) = evolve_conn_with_update(&mut conn, &current)?;
        publish_strategy_update(&current, &update);
        if current == scope {
            project_report = Some(report);
        } else if project_report.is_none() {
            // Keep a fallback only until the project scope report arrives.
            project_report = None;
        }
    }
    if let Some(report) = project_report {
        return Ok(report);
    }
    let (report, update) = evolve_conn_with_update(&mut conn, &scope)?;
    publish_strategy_update(&scope, &update);
    Ok(report)
}

fn rollback_conn_with_transition(
    conn: &mut Connection,
    scope: &str,
) -> Result<(EvoStrategy, Option<RollbackTransition>), String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;

    let active = store::get_active_strategy(conn, &scope)?;
    let previous_id = store::get_active_row(conn, &scope)?.and_then(|(_, previous)| previous);
    let mut target = match previous_id {
        Some(previous_id) if previous_id != active.id => {
            store::get_strategy(conn, &previous_id, &scope)?
        }
        _ => None,
    };
    if target.is_none() {
        target = Some(store::ensure_standard_strategy(conn, &scope, now)?);
    }
    let target = target.ok_or_else(|| "failed to resolve EVO rollback target".to_string())?;
    if target.id == active.id {
        return Ok((active, None));
    }

    let episodes = store::list_episodes_for_scope(conn, &scope, MAX_EPISODES_LOADED)?;
    let episodes_considered = episodes.len();
    let mut evidence_ids: Vec<String> = episodes
        .into_iter()
        .filter(is_validated_episode)
        .map(|episode| episode.id)
        .collect();
    let validated_episodes = evidence_ids.len();
    if evidence_ids.is_empty() {
        evidence_ids = store::episode_ids_for_scope(conn, &scope, MAX_EPISODES_LOADED)?;
    }
    let diff_json = serde_json::json!({
        "from": strategy_summary_json(&active),
        "to": strategy_summary_json(&target),
        "reason": "explicit rollback",
    })
    .to_string();

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("evo rollback transaction: {e}"))?;
    store::set_strategy_status(&tx, &active.id, &scope, "retired", now)?;
    store::set_strategy_status(&tx, &target.id, &scope, "active", now)?;
    store::update_active_row(&tx, &scope, &target.id, None, now)?;
    store::insert_registry_row(
        &tx,
        &scope,
        &target.id,
        Some(&active.id),
        &diff_json,
        &evidence_json(&evidence_ids),
        "rollback",
        now,
    )?;
    let message = format!("rolled back from '{}' to '{}'", active.name, target.name);
    store::set_last_report(&tx, &scope, &message, now)?;
    tx.commit()
        .map_err(|e| format!("evo rollback commit: {e}"))?;

    let restored = store::get_strategy(conn, &target.id, &scope)?.unwrap_or(target);
    Ok((
        restored,
        Some(RollbackTransition {
            previous: active,
            validated_episodes,
            episodes_considered,
        }),
    ))
}

#[cfg(test)]
fn rollback_conn(conn: &mut Connection, scope: &str) -> Result<EvoStrategy, String> {
    rollback_conn_with_transition(conn, scope).map(|(restored, _)| restored)
}

/// Explicitly restore the previous active strategy (or standard) and record a
/// registry `rollback` verdict. Emits `evo.strategy.updated` when the active
/// strategy actually changed.
pub fn rollback(dir: &str) -> Result<EvoStrategy, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    let (restored, transition) = rollback_conn_with_transition(&mut conn, &scope)?;
    if let Some(transition) = transition {
        let update = EvoStrategyUpdate {
            kind: "rolled_back".to_string(),
            strategy_id: Some(restored.id.clone()),
            strategy_name: Some(restored.name.clone()),
            previous_strategy_id: Some(transition.previous.id.clone()),
            previous_strategy_name: Some(transition.previous.name.clone()),
            generation: restored.generation,
            bot_id: restored.bot_id.clone(),
            genome: Some(restored.genome.clone()),
            benchmark_verdict: None,
            benchmark_message: None,
            message: format!(
                "rolled back from '{}' to '{}'",
                transition.previous.name, restored.name
            ),
            validated_episodes: transition.validated_episodes,
            episodes_considered: transition.episodes_considered,
            promoted_count: 0,
            rejected_count: 0,
        };
        publish_strategy_update(&scope, &update);
    }
    Ok(restored)
}

fn status_conn(conn: &mut Connection, scope: &str) -> Result<EvoStatus, String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;
    let active = store::get_active_strategy(conn, &scope)?;
    let strategies = store::list_strategies_for_scope(conn, &scope)?;
    let (total_episodes, validated_episodes) = store::count_episodes_for_scope(conn, &scope)?;
    let last_report = store::get_last_report(conn, &scope)?;
    let benchmark = store::latest_registry_benchmark_json(conn, &scope)?
        .and_then(|raw| serde_json::from_str::<EvoBenchmarkSummary>(&raw).ok());
    let previous = match store::get_active_row(conn, &scope)? {
        Some((_, Some(previous_id))) if previous_id != active.id => {
            store::get_strategy(conn, &previous_id, &scope)?
        }
        _ => None,
    };
    let pending_proposals = {
        let _ = proposals::ensure_schema(conn);
        proposals::pending_count(conn, &scope).unwrap_or(0)
    };
    // Mirror the runtime path: attach lessons before rendering the guidance so
    // the panel shows the exact text the next run will receive.
    let guided = attach_lessons(conn, &scope, None, active.clone());
    let effective_guidance = guidance_for(&guided);
    Ok(EvoStatus {
        scope,
        active,
        strategies,
        validated_episodes,
        total_episodes,
        last_report,
        benchmark,
        effective_guidance,
        min_validated_episodes: MIN_VALIDATED_EPISODES,
        previous,
        pending_proposals,
    })
}

pub fn status(dir: &str) -> Result<EvoStatus, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    status_conn(&mut conn, &scope)
}

fn diff_text(value: &serde_json::Value, path: &[&str]) -> Option<String> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn diff_number(value: &serde_json::Value, path: &[&str]) -> Option<f64> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current.as_f64()
}

fn history_entry_from_row(
    row: store::RegistryRow,
    names: &std::collections::HashMap<String, String>,
) -> EvoHistoryEntry {
    let diff = serde_json::from_str::<serde_json::Value>(&row.diff_json)
        .unwrap_or(serde_json::Value::Null);
    let strategy_name = diff_text(&diff, &["candidate", "name"])
        .or_else(|| diff_text(&diff, &["to", "name"]))
        .or_else(|| names.get(&row.strategy_id).cloned())
        .unwrap_or_else(|| row.strategy_id.clone());
    let previous_strategy_name = row.previous_strategy_id.as_ref().map(|previous_id| {
        diff_text(&diff, &["baseline", "name"])
            .or_else(|| diff_text(&diff, &["from", "name"]))
            .or_else(|| names.get(previous_id).cloned())
            .unwrap_or_else(|| previous_id.clone())
    });
    let benchmark_verdict = diff_text(&diff, &["benchmark", "verdict"]);
    let benchmark_message = diff_text(&diff, &["benchmark", "message"]);
    let reason = diff_text(&diff, &["reason"]).or_else(|| benchmark_message.clone());
    let candidate_fitness = diff_number(&diff, &["candidate_fitness"]);
    let baseline_fitness = diff_number(&diff, &["baseline_fitness"]);
    let fitness_delta = match (candidate_fitness, baseline_fitness) {
        (Some(candidate), Some(baseline)) => Some(candidate - baseline),
        _ => {
            let previous_combined = diff_number(&diff, &["previous_combined_fitness"]);
            let active_combined = diff_number(&diff, &["active_combined_fitness"]);
            match (previous_combined, active_combined) {
                (Some(previous), Some(active)) => Some(previous - active),
                _ => diff_number(&diff, &["benchmark", "fitness_delta"]),
            }
        }
    };
    let validated_episodes = diff
        .get("validated_episodes")
        .and_then(serde_json::Value::as_u64)
        .map(|value| value as usize);
    let generation = diff
        .get("generation")
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            diff.get("candidate")
                .and_then(|candidate| candidate.get("generation"))
                .and_then(serde_json::Value::as_i64)
        })
        .or_else(|| {
            diff.get("to")
                .and_then(|target| target.get("generation"))
                .and_then(serde_json::Value::as_i64)
        });
    let evidence_ids =
        serde_json::from_str::<Vec<String>>(&row.source_episodes_json).unwrap_or_default();
    EvoHistoryEntry {
        id: row.id,
        scope: row.scope,
        version: row.version,
        verdict: row.verdict,
        strategy_id: row.strategy_id,
        strategy_name,
        previous_strategy_id: row.previous_strategy_id,
        previous_strategy_name,
        reason,
        benchmark_verdict,
        benchmark_message,
        fitness_delta,
        validated_episodes,
        generation,
        evidence_ids,
        created_at_ms: row.created_at_ms,
        diff,
    }
}

fn list_history_conn(
    conn: &mut Connection,
    scope: &str,
    limit: usize,
) -> Result<Vec<EvoHistoryEntry>, String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;
    let rows = store::list_registry_for_scope(conn, &scope, limit)?;
    let strategies = store::list_strategies_for_scope(conn, &scope).unwrap_or_default();
    let names: std::collections::HashMap<String, String> = strategies
        .into_iter()
        .map(|strategy| (strategy.id.clone(), strategy.name.clone()))
        .collect();
    Ok(rows
        .into_iter()
        .map(|row| history_entry_from_row(row, &names))
        .collect())
}

/// Durable registry timeline for a scope (promotions, rejections, rollbacks).
pub fn list_history(dir: &str, limit: usize) -> Result<Vec<EvoHistoryEntry>, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    list_history_conn(&mut conn, &scope, limit)
}

fn list_strategies_conn(conn: &mut Connection, scope: &str) -> Result<Vec<EvoStrategy>, String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;
    store::list_strategies_for_scope(conn, &scope)
}

pub fn list_strategies(dir: &str) -> Result<Vec<EvoStrategy>, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    list_strategies_conn(&mut conn, &scope)
}

fn list_episodes_conn(
    conn: &mut Connection,
    scope: &str,
    limit: usize,
) -> Result<Vec<EvoEpisode>, String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;
    let limit = limit.min(MAX_EPISODES_LOADED);
    store::list_episodes_for_scope(conn, &scope, limit)
}

pub fn list_episodes(dir: &str, limit: usize) -> Result<Vec<EvoEpisode>, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    list_episodes_conn(&mut conn, &scope, limit)
}

fn evaluate_genome_conn(
    conn: &mut Connection,
    scope: &str,
    candidate_genome_json: &str,
    limit: Option<usize>,
) -> Result<EvoEvaluationReport, String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;
    let active = store::get_active_strategy(conn, &scope)?;
    let candidate_genome = parse_genome_json_strict(candidate_genome_json)?;
    let limit = limit
        .unwrap_or(MAX_EPISODES_LOADED)
        .min(MAX_EPISODES_LOADED);
    let mut episodes = store::list_episodes_for_scope(conn, &scope, limit)?;
    episodes.reverse();
    let episodes_considered = episodes.len();
    let validated_episodes = episodes
        .iter()
        .filter(|episode| is_validated_episode(episode))
        .count();
    let replay_baseline = evaluate_fitness(&active, &episodes);
    let mut candidate_strategy = active.clone();
    candidate_strategy.genome = candidate_genome.clone();
    let candidate_verification = candidate_genome
        .verification
        .strategy
        .trim()
        .to_ascii_lowercase();
    candidate_strategy.verify_before_done = matches!(
        candidate_verification.as_str(),
        "focused" | "affected_tests" | "affected-tests" | "full"
    ) || candidate_genome.verification.full_suite_fallback;
    candidate_strategy.investigate_first = candidate_genome
        .planning
        .strategy
        .to_ascii_lowercase()
        .contains("investigate");
    candidate_strategy.max_continuation_nudges = candidate_genome
        .recovery
        .max_retries
        .saturating_add(2)
        .clamp(1, 5);
    let replay_candidate = evaluate_fitness(&candidate_strategy, &episodes);
    let comparison = benchmark::compare_genomes(&active.genome, &candidate_genome);
    let baseline_combined =
        benchmark::combined_fitness(replay_baseline.score, comparison.baseline_fitness);
    let candidate_combined =
        benchmark::combined_fitness(replay_candidate.score, comparison.candidate_fitness);
    let fitness_delta = (candidate_combined - baseline_combined) * 1_000_000.0;
    let fitness_delta = fitness_delta.round() / 1_000_000.0;
    let eligible = validated_episodes >= MIN_VALIDATED_EPISODES
        && comparison.correctness_pass
        && comparison.regression_pass
        && candidate_combined > baseline_combined + PROMOTION_MARGIN + 1e-9;
    let verdict = if eligible {
        "eligible"
    } else if !comparison.regression_pass {
        "regressed"
    } else if validated_episodes < MIN_VALIDATED_EPISODES {
        "insufficient_episodes"
    } else {
        "rejected"
    };
    let message = if eligible {
        format!(
            "candidate genome is eligible: combined fitness {:.4} vs baseline {:.4} (benchmark {:.4} vs {:.4}, {} validated episode(s))",
            candidate_combined,
            baseline_combined,
            comparison.candidate_fitness,
            comparison.baseline_fitness,
            validated_episodes
        )
    } else if !comparison.regression_pass {
        format!("candidate genome regressed: {}", comparison.message)
    } else if validated_episodes < MIN_VALIDATED_EPISODES {
        format!(
            "insufficient validated episodes ({validated_episodes}/{MIN_VALIDATED_EPISODES}); {}",
            comparison.message
        )
    } else {
        format!(
            "candidate genome did not beat baseline by margin {:.2}: combined {:.4} vs {:.4}; {}",
            PROMOTION_MARGIN, candidate_combined, baseline_combined, comparison.message
        )
    };
    let summary = benchmark_summary_from(&comparison, verdict, message.clone());
    Ok(EvoEvaluationReport {
        scope,
        baseline_strategy_id: active.id.clone(),
        baseline_name: active.name.clone(),
        baseline_fitness: baseline_combined,
        candidate_fitness: candidate_combined,
        fitness_delta,
        replay_baseline_fitness: replay_baseline.score,
        replay_candidate_fitness: replay_candidate.score,
        benchmark_baseline_fitness: comparison.baseline_fitness,
        benchmark_candidate_fitness: comparison.candidate_fitness,
        correctness_pass: comparison.correctness_pass,
        regression_pass: comparison.regression_pass,
        eligible,
        verdict: verdict.to_string(),
        message,
        episodes_considered,
        validated_episodes,
        scenarios: comparison.scenarios,
        benchmark: summary,
    })
}

/// Evaluate a candidate genome JSON against the active strategy using both
/// recorded episodes (up to `limit`) and the deterministic benchmark suite.
pub fn evaluate_genome(
    dir: &str,
    candidate_genome_json: &str,
    limit: Option<usize>,
) -> Result<EvoEvaluationReport, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = open_connection()?;
    evaluate_genome_conn(&mut conn, &scope, candidate_genome_json, limit)
}

// ---------------------------------------------------------------------------
// Tauri commands (registered by the runtime integration module).
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn evo_status(app_handle: tauri::AppHandle, dir: String) -> Result<EvoStatus, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || status(&dir))
        .await
        .map_err(|e| format!("evo_status join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_history(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<EvoHistoryEntry>, String> {
    configure_from_app_handle(&app_handle)?;
    let limit = limit.unwrap_or(25);
    tauri::async_runtime::spawn_blocking(move || list_history(&dir, limit))
        .await
        .map_err(|e| format!("evo_history join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_strategies(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<Vec<EvoStrategy>, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || list_strategies(&dir))
        .await
        .map_err(|e| format!("evo_strategies join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_episodes(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<EvoEpisode>, String> {
    configure_from_app_handle(&app_handle)?;
    let limit = limit.unwrap_or(100);
    tauri::async_runtime::spawn_blocking(move || list_episodes(&dir, limit))
        .await
        .map_err(|e| format!("evo_episodes join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_evolve(app_handle: tauri::AppHandle, dir: String) -> Result<EvoReport, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || evolve(&dir))
        .await
        .map_err(|e| format!("evo_evolve join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_rollback(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<EvoStrategy, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || rollback(&dir))
        .await
        .map_err(|e| format!("evo_rollback join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_skills(
    app_handle: tauri::AppHandle,
    dir: String,
    bot_id: Option<String>,
) -> Result<Vec<EvoSkill>, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || skills::list_skills(&dir, bot_id.as_deref()))
        .await
        .map_err(|e| format!("evo_skills join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_share_skill(
    app_handle: tauri::AppHandle,
    dir: String,
    skill_id: String,
    target_bot_ids: Option<Vec<String>>,
) -> Result<EvoSkill, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        skills::share_skill(&dir, &skill_id, target_bot_ids)
    })
    .await
    .map_err(|e| format!("evo_share_skill join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_evaluate(
    app_handle: tauri::AppHandle,
    dir: String,
    genome_json: String,
    limit: Option<usize>,
) -> Result<EvoEvaluationReport, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || evaluate_genome(&dir, &genome_json, limit))
        .await
        .map_err(|e| format!("evo_evaluate join failed: {e}"))?
}

/// Apply independent ground-truth evidence to the episode of one session.
/// Idempotent by `evidence_key`; safe to call after the run settled.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn evo_record_outcome(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: String,
    evidence_key: String,
    verdict: String,
    category: Option<String>,
    model: Option<String>,
    detail: Option<String>,
) -> Result<Option<EvoEpisode>, String> {
    configure_from_app_handle(&app_handle)?;
    let verdict = OutcomeVerdict::parse(&verdict)
        .ok_or_else(|| format!("unknown outcome verdict '{verdict}'"))?;
    let category = category.as_deref().and_then(FailureCategory::parse);
    let mut evidence = OutcomeEvidence::new(evidence_key, verdict);
    evidence.category = category;
    evidence.model = model.unwrap_or_default();
    if let Some(detail) = detail {
        evidence.detail = detail;
    }
    tauri::async_runtime::spawn_blocking(move || {
        record_outcome_evidence(&dir, &session_id, evidence)
    })
    .await
    .map_err(|e| format!("evo_record_outcome join failed: {e}"))?
}

/// Lessons visible to a project: its own, its Crew bot scopes and global ones.
#[tauri::command]
pub async fn evo_lessons(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<Vec<EvoLesson>, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        store::ensure_schema(&conn)?;
        lessons::list_lessons(&conn, &dir)
    })
    .await
    .map_err(|e| format!("evo_lessons join failed: {e}"))?
}

/// One arm's Bayesian summary for a context bucket.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoBanditArm {
    pub strategy_id: String,
    pub name: String,
    pub status: String,
    pub trials: u32,
    pub wins: u32,
    pub bucket_trials: u32,
    pub bucket_wins: u32,
    /// Posterior mean of the win rate for this bucket.
    pub posterior_mean: f64,
    /// Central 90% credible interval for the win rate.
    pub lower_90: f64,
    pub upper_90: f64,
    /// Negative selection: the arm's best credible rate is below the best
    /// challenger's worst credible rate, so further exploration is wasted.
    #[serde(default)]
    pub dominated: bool,
}

/// Observable snapshot of one contextual bandit decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoBanditReport {
    pub bucket: String,
    pub decisive_episodes: usize,
    pub min_evidence: usize,
    pub exploration_allowed: bool,
    pub active_strategy_id: String,
    pub chosen_strategy_id: String,
    pub explored: bool,
    pub arms: Vec<EvoBanditArm>,
    pub samples: Vec<(String, f64)>,
}

fn bandit_report_conn(
    conn: &mut Connection,
    scope: &str,
    goal: &str,
    context: &str,
) -> Result<EvoBanditReport, String> {
    let scope = store::normalize_scope(scope);
    store::ensure_schema(conn)?;
    let active = select_strategy_scoped_conn(conn, &scope, None, None)?;
    let owner = active.scope.clone();
    let bucket = selection::task_bucket(goal, context);
    let episodes = judged(conn, &owner, None)?;
    let strategies: Vec<EvoStrategy> = store::list_strategies_for_scope(conn, &owner)?
        .into_iter()
        .filter(|strategy| matches!(strategy.status.as_str(), "active" | "candidate"))
        .collect();
    let records = selection::arm_records(&episodes, &strategies, bucket);
    let active_rate = records
        .iter()
        .find(|record| record.strategy_id == active.id)
        .map(|record| (record.wins as f64 + 1.0) / (record.trials as f64 + 2.0))
        .unwrap_or(0.5);
    let mut arms: Vec<EvoBanditArm> = strategies
        .iter()
        .filter_map(|strategy| {
            let record = records
                .iter()
                .find(|record| record.strategy_id == strategy.id)?;
            let (alpha, beta) = selection::posterior(record, active_rate);
            Some(EvoBanditArm {
                strategy_id: strategy.id.clone(),
                name: strategy.name.clone(),
                status: strategy.status.clone(),
                trials: record.trials,
                wins: record.wins,
                bucket_trials: record.bucket_trials,
                bucket_wins: record.bucket_wins,
                posterior_mean: alpha / (alpha + beta),
                lower_90: selection::beta_quantile(0.05, alpha, beta),
                upper_90: selection::beta_quantile(0.95, alpha, beta),
                dominated: false,
            })
        })
        .collect();
    // Negative selection: an arm whose whole credible range is below the
    // lower bound of a better-evidenced arm is not worth another sample.
    let best_lower = arms
        .iter()
        .filter(|arm| {
            arm.strategy_id != active.id && arm.trials >= selection::MIN_CONFIDENCE_TRIALS
        })
        .map(|arm| arm.lower_90)
        .fold(0.0f64, f64::max);
    for arm in &mut arms {
        arm.dominated = arm.strategy_id != active.id
            && best_lower > 0.0
            && arm.trials >= selection::MIN_CONFIDENCE_TRIALS
            && arm.upper_90 < best_lower;
    }
    let mut rng = rand::rngs::StdRng::from_entropy();
    let decision = selection::decide(&mut rng, &active.id, &records, bucket);
    Ok(EvoBanditReport {
        bucket: bucket.to_string(),
        decisive_episodes: selection::decisive_total(&records),
        min_evidence: selection::MIN_EVIDENCE_TO_EXPLORE,
        exploration_allowed: selection::decisive_total(&records)
            >= selection::MIN_EVIDENCE_TO_EXPLORE,
        active_strategy_id: active.id,
        chosen_strategy_id: decision.chosen,
        explored: decision.explored,
        arms,
        samples: decision.samples,
    })
}

fn promote_arm_conn(
    conn: &mut Connection,
    dir: &str,
    strategy_id: &str,
) -> Result<EvoStrategy, String> {
    let scope = store::normalize_scope(dir);
    store::ensure_schema(conn)?;
    store::ensure_scope_seeded(conn, &scope, store::now_ms())?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let active_id = store::get_active_row(&tx, &scope)?
        .ok_or("missing incumbent")?
        .0;
    let active = store::get_strategy(&tx, &active_id, &scope)?.ok_or("missing incumbent")?;
    let target = store::get_strategy_any_scope(&tx, strategy_id)?
        .ok_or_else(|| format!("unknown EVO strategy '{strategy_id}'"))?;
    if target.scope != active.scope {
        return Err("EVO strategy belongs to another scope".to_string());
    }
    if target.id == active.id {
        return Ok(target);
    }
    if target.status != "candidate" {
        return Err("not a candidate".into());
    }
    let episodes = judged(&tx, &scope, None)?;
    let arms = vec![active.clone(), target.clone()];
    let records = selection::arm_records(&episodes, &arms, "");
    let target_record = records
        .iter()
        .find(|record| record.strategy_id == target.id)
        .cloned()
        .ok_or("missing bandit record for target")?;
    let active_record = records
        .iter()
        .find(|record| record.strategy_id == active.id)
        .cloned()
        .ok_or("missing bandit record for active")?;
    if target_record.trials.min(active_record.trials) < selection::MIN_CONFIDENCE_TRIALS {
        return Err(format!(
            "insufficient evidence: '{}' has {} decisive run(s) and '{}' has {}; at least {} each are required",
            target.name,
            target_record.trials,
            active.name,
            active_record.trials,
            selection::MIN_CONFIDENCE_TRIALS
        ));
    }
    let confidence = selection::probability_better(
        target_record.wins,
        target_record.trials,
        active_record.wins,
        active_record.trials,
    );
    if confidence < selection::PROMOTION_CONFIDENCE {
        return Err(format!(
            "insufficient confidence: P('{}' better than '{}') = {:.3} < {:.2}",
            target.name,
            active.name,
            confidence,
            selection::PROMOTION_CONFIDENCE
        ));
    }
    let now = store::now_ms();
    let bench = benchmark::compare_genomes(&active.genome, &target.genome);
    if !bench.correctness_pass || !bench.regression_pass {
        return Err("benchmark veto".into());
    }
    store::clear_canary(&tx, &scope)?;
    store::update_active_row(&tx, &scope, &target.id, Some(&active.id), now)?;
    store::set_strategy_status(&tx, &target.id, &scope, "active", now)?;
    store::set_strategy_status(&tx, &active.id, &scope, "candidate", now)?;
    let evidence_ids: Vec<String> = episodes
        .iter()
        .filter(|episode| episode.strategy_id == target.id)
        .take(100)
        .map(|episode| episode.id.clone())
        .collect();
    let diff_json = serde_json::json!({
        "baseline": strategy_summary_json(&active),
        "candidate": strategy_summary_json(&target),
        "baseline_wins": active_record.wins,
        "baseline_trials": active_record.trials,
        "candidate_wins": target_record.wins,
        "candidate_trials": target_record.trials,
        "probability_better": confidence,
        "required_confidence": selection::PROMOTION_CONFIDENCE,
    })
    .to_string();
    store::insert_registry_row(
        &tx,
        &scope,
        &target.id,
        Some(&active.id),
        &diff_json,
        &evidence_json(&evidence_ids),
        "promoted",
        now,
    )?;
    let message = format!(
        "promoted '{}' over '{}' with P(better) = {:.3} from {} vs {} decisive win(s)",
        target.name, active.name, confidence, target_record.wins, active_record.wins
    );
    store::set_last_report(&tx, &scope, &message, now)?;
    tx.commit()
        .map_err(|e| format!("evo promote commit: {e}"))?;
    Ok(store::get_strategy_any_scope(conn, &target.id)?.unwrap_or(target))
}

/// Create a crossover candidate from two strategies of one scope. With no ids,
/// the active strategy is parent A and the best-evidenced sibling is parent B.
fn crossover_conn(
    conn: &mut Connection,
    dir: &str,
    parent_a: Option<&str>,
    parent_b: Option<&str>,
) -> Result<EvoStrategy, String> {
    let scope = store::normalize_scope(dir);
    store::ensure_schema(conn)?;
    let active = store::get_active_strategy(conn, &scope)?;
    let strategies = store::list_strategies_for_scope(conn, &scope)?;
    let find = |id: &str| {
        strategies
            .iter()
            .find(|strategy| strategy.id == id)
            .cloned()
            .ok_or_else(|| format!("unknown EVO strategy '{id}'"))
    };
    let a = match parent_a {
        Some(id) => find(id)?,
        None => active.clone(),
    };
    let b = match parent_b {
        Some(id) => find(id)?,
        None => strategies
            .iter()
            .filter(|strategy| {
                strategy.id != a.id && strategy.trials >= selection::MIN_CONFIDENCE_TRIALS
            })
            .max_by(|x, y| (x.wins, x.trials).cmp(&(y.wins, y.trials)))
            .cloned()
            .ok_or("no sibling strategy with enough decisive evidence to cross with")?,
    };
    if a.scope != scope || b.scope != scope || a.id == b.id {
        return Err("crossover parents must be two distinct strategies of this scope".into());
    }
    let mut rng = rand::rngs::StdRng::from_entropy();
    let genome = crossover_genomes(&a.genome, &b.genome, &mut rng);
    let (first, second) = if a.name <= b.name {
        (a.name.clone(), b.name.clone())
    } else {
        (b.name.clone(), a.name.clone())
    };
    let spec = engine::MutationSpec {
        name: format!("crossover-{first}-{second}"),
        description: format!(
            "Uniform crossover of '{}' and '{}' genomes.",
            a.name, b.name
        ),
        guidance: active.guidance.clone(),
        verify_before_done: a.verify_before_done || b.verify_before_done,
        investigate_first: a.investigate_first || b.investigate_first,
        max_continuation_nudges: a.max_continuation_nudges.max(b.max_continuation_nudges),
        genome,
        source: "crossover".to_string(),
        reason: format!(
            "uniform crossover of '{}' ({} {}/{}) and '{}' ({} {}/{})",
            a.name, a.scope, a.wins, a.trials, b.name, b.scope, b.wins, b.trials
        ),
    };
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("evo crossover begin: {e}"))?;
    let now = store::now_ms();
    let candidate = store::resolve_or_create_candidate(&tx, &scope, &spec, &active, now)?
        .ok_or("crossover rejected: strategy cap reached or identical to the active genome")?;
    tx.commit()
        .map_err(|e| format!("evo crossover commit: {e}"))?;
    Ok(candidate)
}

/// Create a candidate strategy by crossing two genomes of one scope.
#[tauri::command]
pub async fn evo_crossover(
    app_handle: tauri::AppHandle,
    dir: String,
    parent_a: Option<String>,
    parent_b: Option<String>,
) -> Result<EvoStrategy, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = open_connection()?;
        crossover_conn(&mut conn, &dir, parent_a.as_deref(), parent_b.as_deref())
    })
    .await
    .map_err(|e| format!("evo_crossover join failed: {e}"))?
}

/// One persisted bandit decision, for the observability surface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvoSelectionRow {
    pub bucket: String,
    pub active_strategy_id: String,
    pub chosen_strategy_id: String,
    pub explored: bool,
    pub samples_json: String,
    pub created_at_ms: i64,
}

fn list_selections_conn(
    conn: &Connection,
    dir: &str,
    limit: usize,
) -> Result<Vec<EvoSelectionRow>, String> {
    let scope = store::normalize_scope(dir);
    store::ensure_schema(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT bucket, active_strategy_id, chosen_strategy_id, explored, samples_json, created_at_ms
             FROM haru_evo_selections WHERE scope = ?1
             ORDER BY created_at_ms DESC, id DESC LIMIT ?2",
        )
        .map_err(|e| format!("evo selections prepare: {e}"))?;
    let rows = stmt
        .query_map(rusqlite::params![scope, limit.min(500) as i64], |row| {
            Ok(EvoSelectionRow {
                bucket: row.get(0)?,
                active_strategy_id: row.get(1)?,
                chosen_strategy_id: row.get(2)?,
                explored: row.get::<_, i64>(3)? != 0,
                samples_json: row.get(4)?,
                created_at_ms: row.get(5)?,
            })
        })
        .map_err(|e| format!("evo selections query: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("evo selections row: {e}"))?);
    }
    Ok(out)
}

/// Start a canary: route a bounded fraction of real sessions to one candidate
/// so it can accumulate decisive evidence. Refused when the candidate is
/// credibly worse than the incumbent or already active.
fn canary_start_conn(
    conn: &mut Connection,
    dir: &str,
    strategy_id: &str,
    fraction: Option<f64>,
) -> Result<store::EvoCanary, String> {
    let scope = store::normalize_scope(dir);
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(conn, &scope, now)?;
    let active_id = store::get_active_row(conn, &scope)?
        .ok_or("missing incumbent")?
        .0;
    let active = store::get_strategy(conn, &active_id, &scope)?.ok_or("missing incumbent")?;
    let target = store::get_strategy_any_scope(conn, strategy_id)?
        .ok_or_else(|| format!("unknown EVO strategy '{strategy_id}'"))?;
    if target.scope != scope {
        return Err("EVO strategy belongs to another scope".to_string());
    }
    if target.id == active.id {
        return Err("the strategy is already active".to_string());
    }
    if target.status != "candidate" {
        return Err(format!("'{}' is not a candidate", target.name));
    }
    let episodes = judged(conn, &scope, None)?;
    let records = selection::arm_records(&episodes, &[target.clone(), active.clone()], "");
    let confidence = selection::probability_better(
        records[0].wins,
        records[0].trials,
        records[1].wins,
        records[1].trials,
    );
    if confidence < 0.25 {
        return Err(format!(
            "insufficient evidence: P('{}' better than '{}') = {:.3} is too low for a canary",
            target.name, active.name, confidence
        ));
    }
    if fraction.is_some_and(|value| !value.is_finite()) {
        return Err("canary fraction must be finite".into());
    }
    let fraction = fraction.unwrap_or(0.05).clamp(0.05, CANARY_MAX_FRACTION);
    store::set_canary(conn, &scope, &target.id, fraction, now)?;
    Ok(store::EvoCanary {
        scope,
        strategy_id: target.id,
        fraction,
        started_at_ms: now,
    })
}

/// Start canarying a candidate strategy on a bounded share of sessions.
#[tauri::command]
pub async fn evo_canary_start(
    app_handle: tauri::AppHandle,
    dir: String,
    strategy_id: String,
    fraction: Option<f64>,
) -> Result<store::EvoCanary, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = open_connection()?;
        canary_start_conn(&mut conn, &dir, &strategy_id, fraction)
    })
    .await
    .map_err(|e| format!("evo_canary_start join failed: {e}"))?
}

/// Stop routing traffic to the current canary.
#[tauri::command]
pub async fn evo_canary_stop(app_handle: tauri::AppHandle, dir: String) -> Result<bool, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        let scope = store::normalize_scope(&dir);
        store::ensure_schema(&conn)?;
        store::clear_canary(&conn, &scope)
    })
    .await
    .map_err(|e| format!("evo_canary_stop join failed: {e}"))?
}

/// Current canary for a project, if any.
#[tauri::command]
pub async fn evo_canary(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<Option<store::EvoCanary>, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        let scope = store::normalize_scope(&dir);
        store::ensure_schema(&conn)?;
        store::get_canary(&conn, &scope)
    })
    .await
    .map_err(|e| format!("evo_canary join failed: {e}"))?
}

/// Recent contextual-bandit decisions for one project, newest first.
#[tauri::command]
pub async fn evo_selections(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
) -> Result<Vec<EvoSelectionRow>, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        list_selections_conn(&conn, &dir, limit.unwrap_or(50))
    })
    .await
    .map_err(|e| format!("evo_selections join failed: {e}"))?
}

/// Bayesian snapshot of the contextual bandit for a task, including each
/// arm's posterior credible interval and the sampled decision.
#[tauri::command]
pub async fn evo_bandit_report(
    app_handle: tauri::AppHandle,
    dir: String,
    goal: Option<String>,
    context: Option<String>,
) -> Result<EvoBanditReport, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = open_connection()?;
        bandit_report_conn(
            &mut conn,
            &dir,
            goal.as_deref().unwrap_or(""),
            context.as_deref().unwrap_or(""),
        )
    })
    .await
    .map_err(|e| format!("evo_bandit_report join failed: {e}"))?
}

/// Promote an explored strategy to active only when its ground-truth record
/// is credibly better than the active one. This is the only path where bandit
/// evidence moves the persisted active pointer.
#[tauri::command]
pub async fn evo_promote_arm(
    app_handle: tauri::AppHandle,
    dir: String,
    strategy_id: String,
) -> Result<EvoStrategy, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = open_connection()?;
        promote_arm_conn(&mut conn, &dir, &strategy_id)
    })
    .await
    .map_err(|e| format!("evo_promote_arm join failed: {e}"))?
}

/// Run one bounded supervisor tick for a project.
#[tauri::command]
pub async fn evo_supervisor_tick(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<supervisor::TickReport, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = open_connection()?;
        let scope = store::normalize_scope(&dir);
        supervisor::tick(&mut conn, &scope, &supervisor::ResourcePolicy::default())
    })
    .await
    .map_err(|e| format!("evo_supervisor_tick join failed: {e}"))?
}

/// Everything the supervisor has learned for a project: diagnoses, the
/// population frontier, experiments, proposals and pending jobs.
#[tauri::command]
pub async fn evo_intelligence(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<serde_json::Value, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = open_connection()?;
        let scope = store::normalize_scope(&dir);
        intelligence_conn(&mut conn, &scope)
    })
    .await
    .map_err(|e| format!("evo_intelligence join failed: {e}"))?
}

fn intelligence_conn(conn: &mut Connection, scope: &str) -> Result<serde_json::Value, String> {
    store::ensure_schema(conn)?;
    let strategies = store::list_strategies_for_scope(conn, scope)?;
    let episodes = judged(conn, scope, None)?;
    let costs = trace::token_costs(conn, scope).unwrap_or_default();
    let members = population::members_with_token_costs(&episodes, &strategies, &costs);
    let summary = population::summarize(&members);
    let frontier_members: Vec<&population::PopulationMember> = members
        .iter()
        .filter(|member| summary.frontier.contains(&member.id))
        .collect();
    Ok(serde_json::json!({
        "scope": scope,
        "diagnostics": supervisor::diagnostics_summary(conn, scope)?,
        "population": summary,
        "frontier_members": frontier_members,
        "cache": trace::cache_stats(conn, scope).ok().map(|stats| serde_json::json!({
            "turns": stats.turns,
            "prompt_tokens": stats.prompt_tokens,
            "cached_tokens": stats.cached_tokens,
            "hit_rate": stats.hit_rate(),
        })),
        "calibration": classification::calibration(conn, scope).ok().map(|c| c.to_json()),
        "experiments": experiments::list(conn, scope, 20)?,
        "proposals": proposals::list(conn, scope, 20)?,
        "pending_jobs": supervisor::pending_count(conn, scope)?,
        "paused": conn.query_row("SELECT EXISTS(SELECT 1 FROM haru_evo_paused WHERE scope=?)",[scope],|r|r.get::<_,bool>(0)).map_err(|e|e.to_string())?,
        "judged_sessions": episodes.iter().take(100).map(|e|serde_json::json!({
            "session":e.session_id,"outcome":e.outcome,"duration_ms":e.duration_ms,"tools":e.tool_calls
        })).collect::<Vec<_>>(),
        "reports": supervisor::reports(conn, scope)?,
    }))
}

#[tauri::command]
pub async fn evo_proposals(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<Vec<proposals::Proposal>, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        let scope = store::normalize_scope(&dir);
        proposals::list(&conn, &scope, 50)
    })
    .await
    .map_err(|e| format!("evo_proposals join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_proposal_decide(
    app_handle: tauri::AppHandle,
    id: String,
    approve: bool,
) -> Result<proposals::Proposal, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        proposals::decide(&conn, &id, approve)
    })
    .await
    .map_err(|e| format!("evo_proposal_decide join failed: {e}"))?
}

/// Read or set cross-project lesson sharing. Off unless the person opts in;
/// existing global lessons stay visible in the inspector but are not served.
#[tauri::command]
pub async fn evo_cross_project_sharing(
    app_handle: tauri::AppHandle,
    enabled: Option<bool>,
) -> Result<bool, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        if let Some(enabled) = enabled {
            store::set_setting(
                &conn,
                store::SETTING_CROSS_PROJECT_SHARING,
                if enabled { "true" } else { "false" },
            )?;
        }
        store::cross_project_sharing(&conn)
    })
    .await
    .map_err(|e| format!("evo_cross_project_sharing join failed: {e}"))?
}

#[tauri::command]
pub async fn evo_supervisor_control(
    app_handle: tauri::AppHandle,
    dir: String,
    action: String,
) -> Result<usize, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        supervisor::control(&conn, &store::normalize_scope(&dir), &action)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// One scheduler pass over every scope with queued supervisor work.
#[tauri::command]
pub async fn evo_supervisor_tick_all(
    app_handle: tauri::AppHandle,
) -> Result<Vec<(String, supervisor::TickReport)>, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = open_connection()?;
        supervisor::tick_all(&mut conn, &supervisor::ResourcePolicy::default())
    })
    .await
    .map_err(|e| format!("evo_supervisor_tick_all join failed: {e}"))?
}

/// Deterministic plan for the next strategy generation. It creates nothing:
/// each slot still goes through mutation/crossover and independent evidence.
#[tauri::command]
pub async fn evo_generation_plan(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<population::GenerationPlan, String> {
    configure_from_app_handle(&app_handle)?;
    tauri::async_runtime::spawn_blocking(move || {
        let conn = open_connection()?;
        let scope = store::normalize_scope(&dir);
        let strategies = store::list_strategies_for_scope(&conn, &scope)?;
        let episodes = judged(&conn, &scope, None)?;
        let members = population::members(&episodes, &strategies);
        Ok(population::plan_generation(
            &members,
            &population::GenerationConfig::default(),
        ))
    })
    .await
    .map_err(|e| format!("evo_generation_plan join failed: {e}"))?
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::outcome::EpisodeOutcome;
    use super::EvoEpisode;

    pub(crate) fn episode(strategy_id: &str, outcome: EpisodeOutcome) -> EvoEpisode {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        EvoEpisode {
            id: format!("ep-{n}"),
            thread_id: None,
            session_id: format!("session-{n}"),
            strategy_id: strategy_id.to_string(),
            goal: "fix the failing test".to_string(),
            context: "repair".to_string(),
            success: matches!(
                outcome,
                EpisodeOutcome::VerifiedSuccess | EpisodeOutcome::PartialSuccess
            ),
            verified: true,
            validated: true,
            files_changed: 1,
            tool_calls: 5,
            had_error: false,
            duration_ms: 1_000,
            evidence: "tests pass".to_string(),
            created_at_ms: n as i64,
            outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        store::ensure_schema(&conn).expect("evo schema");
        conn
    }

    fn validated_signal() -> EvoTurnSignal {
        EvoTurnSignal {
            success: true,
            verified: true,
            ..Default::default()
        }
    }

    fn failed_signal() -> EvoTurnSignal {
        EvoTurnSignal {
            success: false,
            verified: false,
            had_error: true,
            tool_calls: 10,
            files_changed: 4,
            ..Default::default()
        }
    }

    fn standard_for(conn: &mut Connection, dir: &str) -> EvoStrategy {
        list_strategies_conn(conn, dir)
            .expect("strategies")
            .into_iter()
            .find(|strategy| strategy.name == "standard")
            .expect("standard seeded")
    }

    fn latest_registry_verdict(conn: &Connection, dir: &str) -> String {
        let scope = store::normalize_scope(dir);
        conn.query_row(
            "SELECT verdict FROM haru_evo_registry WHERE scope = ?1 ORDER BY version DESC LIMIT 1",
            rusqlite::params![scope],
            |row| row.get(0),
        )
        .expect("registry verdict")
    }

    #[test]
    fn seeds_exist_and_default_active_is_standard() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-seed";
        let strategies = list_strategies_conn(&mut conn, dir).expect("list strategies");
        assert_eq!(strategies.len(), 4);
        for name in [
            "standard",
            "verify-first",
            "investigate-first",
            "careful-repair",
        ] {
            assert!(strategies.iter().any(|strategy| strategy.name == name));
            assert!(strategies
                .iter()
                .find(|strategy| strategy.name == name)
                .map(|strategy| !strategy.guidance.trim().is_empty())
                .unwrap_or(false));
        }
        let status = status_conn(&mut conn, dir).expect("status");
        assert_eq!(status.active.name, "standard");
        assert_eq!(status.active.status, "active");
        assert_eq!(status.strategies.len(), 4);
        assert_eq!(status.total_episodes, 0);
        assert_eq!(status.validated_episodes, 0);

        let selected = select_strategy_conn(&mut conn, dir).expect("select");
        assert_eq!(selected.name, "standard");
        assert!(selected.verify_before_done);
        assert!(!selected.investigate_first);
        assert_eq!(selected.max_continuation_nudges, 3);
    }

    #[test]
    fn guidance_is_bounded_and_unknown_falls_back_to_standard() {
        let standard = fallback_standard("scope");
        let guidance = guidance_for(&standard);
        assert!(guidance.chars().count() <= MAX_GUIDANCE_CHARS);
        assert!(guidance.contains("standard"));
        assert!(guidance.contains("verify_before_done=true"));
        assert!(guidance.contains("investigate_first=false"));
        assert!(guidance.to_lowercase().contains("evidence"));

        // Long learned lessons may be clipped, but the mandatory verification
        // lines must survive the budget.
        let mut loaded = standard.clone();
        loaded.lessons = vec!["x".repeat(500), "y".repeat(500), "z".repeat(500)];
        let loaded_guidance = guidance_for(&loaded);
        assert!(loaded_guidance.chars().count() <= MAX_GUIDANCE_CHARS);
        assert!(loaded_guidance.contains("Verification remains mandatory"));
        assert!(loaded_guidance.contains("Completion is decided by concrete evidence"));

        let empty = EvoStrategy {
            id: String::new(),
            name: String::new(),
            description: String::new(),
            guidance: String::new(),
            verify_before_done: false,
            investigate_first: false,
            max_continuation_nudges: 0,
            generation: 1,
            bot_id: None,
            genome: EvoGenome::default(),
            lessons: Vec::new(),
            source: String::new(),
            scope: String::new(),
            status: String::new(),
            version: 0,
            score: 0.0,
            trials: 0,
            wins: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        assert_eq!(guidance_for(&empty), guidance);

        // Structured genome hints appear and verification guidance only adjusts
        // guidance (it never removes the verification requirement).
        assert!(guidance.contains("Genome: plan="));
        assert!(guidance.contains("ver=focused"));
        assert!(guidance
            .contains("security, permissions, and runtime limits remain outside the genome"));
        let mut affected = standard.clone();
        affected.genome.verification.strategy = "affected_tests".to_string();
        let affected_guidance = guidance_for(&affected);
        assert!(affected_guidance.contains("affected tests"));
        assert!(affected_guidance.contains("Verification remains mandatory"));

        let mut long = standard.clone();
        long.guidance = "x".repeat(5000);
        let long_guidance = guidance_for(&long);
        assert_eq!(long_guidance.chars().count(), MAX_GUIDANCE_CHARS);
    }

    #[test]
    fn record_episode_validates_evidence_and_updates_stats() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-record";
        let standard = standard_for(&mut conn, dir);

        let err = record_episode_conn(
            &mut conn,
            dir,
            None,
            "s0",
            &standard.id,
            "goal",
            "context",
            &validated_signal(),
            "   ",
        )
        .expect_err("empty evidence must fail");
        assert!(err.contains("evidence"));

        let episode = record_episode_conn(
            &mut conn,
            dir,
            Some("thread-1"),
            "s1",
            &standard.id,
            "goal-1",
            "implement feature",
            &validated_signal(),
            "cargo test passed",
        )
        .expect("record validated episode");
        assert!(episode.validated);
        assert_eq!(episode.thread_id.as_deref(), Some("thread-1"));

        let updated = list_strategies_conn(&mut conn, dir)
            .unwrap()
            .into_iter()
            .find(|strategy| strategy.id == standard.id)
            .unwrap();
        assert_eq!(updated.trials, 1);
        assert_eq!(updated.wins, 1);
        assert!((updated.score - 2.0 / 3.0).abs() < 1e-9);

        let verification_failed = EvoTurnSignal {
            success: true,
            verified: true,
            verification_failed: true,
            ..Default::default()
        };
        let invalid = record_episode_conn(
            &mut conn,
            dir,
            None,
            "s2",
            &standard.id,
            "goal-2",
            "fix bug",
            &verification_failed,
            "claimed success without passing test",
        )
        .expect("record invalid episode");
        assert!(!invalid.validated);

        // Retry in the same session/goal/strategy updates the same row instead
        // of double-counting trials.
        let retried = record_episode_conn(
            &mut conn,
            dir,
            Some("thread-1"),
            "s1",
            &standard.id,
            "goal-1",
            "implement feature",
            &validated_signal(),
            "cargo test passed on retry",
        )
        .expect("retry episode");
        assert_eq!(retried.id, episode.id);

        let failed = record_episode_conn(
            &mut conn,
            dir,
            None,
            "s3",
            &standard.id,
            "goal-3",
            "fix bug",
            &failed_signal(),
            "cargo test failed",
        )
        .expect("record failed episode");
        assert!(!failed.validated);

        let stats = list_strategies_conn(&mut conn, dir)
            .unwrap()
            .into_iter()
            .find(|strategy| strategy.id == standard.id)
            .unwrap();
        assert_eq!(stats.trials, 1);
        assert_eq!(stats.wins, 1);
        assert!((stats.score - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(list_episodes_conn(&mut conn, dir, 10).unwrap().len(), 3);

        // Unknown strategy id attaches to this scope's standard strategy.
        let attached = record_episode_conn(
            &mut conn,
            dir,
            None,
            "s4",
            "missing-strategy",
            "goal-4",
            "fix bug",
            &failed_signal(),
            "tool failed",
        )
        .expect("unknown strategy attaches to standard");
        assert_eq!(attached.strategy_id, standard.id);
    }

    #[test]
    fn evolve_promotes_candidate_with_validated_evidence() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-promote";
        let standard = standard_for(&mut conn, dir);
        for idx in 0..2 {
            record_episode_conn(
                &mut conn,
                dir,
                Some("thread"),
                &format!("session-{idx}"),
                &standard.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .expect("record validated episode");
        }

        assert!(evolve_conn(&mut conn, dir).unwrap().promoted.is_none());
        seed_challenge(&mut conn, dir);
        let report = evolve_conn(&mut conn, dir).expect("evolve");
        assert!(!report.auto_rolled_back);
        let promoted = report.promoted.as_ref().expect("a candidate is promoted");
        assert_eq!(promoted.name, "careful-repair");
        assert_eq!(promoted.status, "active");
        assert_eq!(report.baseline.as_ref().unwrap().name, "standard");
        assert_eq!(report.episodes_considered, 10);
        assert!(!report.mutations.is_empty());
        assert!(!report.rejected.is_empty());
        assert!(report.message.contains("promoted"));

        let status = status_conn(&mut conn, dir).expect("status");
        assert_eq!(status.active.id, promoted.id);
        assert_eq!(status.active.name, "careful-repair");
        assert_eq!(status.validated_episodes, 6);
        assert_eq!(status.total_episodes, 10);
        assert!(status.last_report.is_some());
        assert!(status.effective_guidance.contains("careful-repair"));
        assert_eq!(status.min_validated_episodes, MIN_VALIDATED_EPISODES);
        assert_eq!(
            status
                .previous
                .as_ref()
                .map(|strategy| strategy.name.as_str()),
            Some("standard")
        );

        let selected = select_strategy_conn(&mut conn, dir).expect("select active");
        assert_eq!(selected.id, promoted.id);

        let strategies = list_strategies_conn(&mut conn, dir).expect("strategies");
        let old_standard = strategies
            .iter()
            .find(|strategy| strategy.id == standard.id)
            .unwrap();
        assert_eq!(old_standard.status, "retired");
        assert_eq!(latest_registry_verdict(&conn, dir), "promoted");

        let registry_source: String = conn
            .query_row(
                "SELECT source_episodes_json FROM haru_evo_registry
                 WHERE scope = ?1 AND verdict = 'promoted'
                 ORDER BY version DESC LIMIT 1",
                rusqlite::params![store::normalize_scope(dir)],
                |row| row.get(0),
            )
            .unwrap();
        let source_ids: Vec<String> = serde_json::from_str(&registry_source).unwrap();
        assert_eq!(source_ids.len(), 6);

        let history = list_history_conn(&mut conn, dir, 10).expect("history");
        let promoted_entry = history
            .iter()
            .find(|entry| entry.verdict == "promoted")
            .expect("promoted history entry");
        assert_eq!(promoted_entry.strategy_name, "careful-repair");
        assert_eq!(
            promoted_entry.previous_strategy_name.as_deref(),
            Some("standard")
        );
        assert!(promoted_entry.fitness_delta.is_some());
        assert_eq!(promoted_entry.evidence_ids.len(), 6);
    }

    #[test]
    fn evolve_rejects_with_insufficient_episodes() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-insufficient";
        let standard = standard_for(&mut conn, dir);
        record_episode_conn(
            &mut conn,
            dir,
            None,
            "only-1",
            &standard.id,
            "fix bug",
            "fix bug",
            &validated_signal(),
            "cargo test passed",
        )
        .expect("record one validated episode");
        record_episode_conn(
            &mut conn,
            dir,
            None,
            "failed-1",
            &standard.id,
            "fix bug",
            "fix bug",
            &failed_signal(),
            "cargo test failed",
        )
        .expect("record failed episode");

        let report = evolve_conn(&mut conn, dir).expect("evolve");
        assert!(!report.auto_rolled_back);
        assert!(report.promoted.is_none());
        assert!(!report.rejected.is_empty());
        assert!(report
            .rejected
            .iter()
            .any(|line| line.contains("insufficient")));
        assert_eq!(report.episodes_considered, 2);
        assert_eq!(status_conn(&mut conn, dir).unwrap().active.name, "standard");
        assert_eq!(latest_registry_verdict(&conn, dir), "rejected");
        // Candidates were persisted but remain candidates, not active.
        let strategies = list_strategies_conn(&mut conn, dir).unwrap();
        assert!(strategies
            .iter()
            .any(|strategy| strategy.name == "careful-repair" && strategy.status == "candidate"));
    }

    #[test]
    fn rollback_restores_previous_and_records_verdict() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-rollback";
        let standard = standard_for(&mut conn, dir);
        for idx in 0..2 {
            record_episode_conn(
                &mut conn,
                dir,
                None,
                &format!("session-{idx}"),
                &standard.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .unwrap();
        }
        seed_challenge(&mut conn, dir);
        let report = evolve_conn(&mut conn, dir).expect("evolve");
        let promoted = report.promoted.expect("promoted");
        assert_eq!(status_conn(&mut conn, dir).unwrap().active.id, promoted.id);

        let restored = rollback_conn(&mut conn, dir).expect("rollback");
        assert_eq!(restored.id, standard.id);
        assert_eq!(restored.name, "standard");
        assert_eq!(restored.status, "active");

        let status = status_conn(&mut conn, dir).unwrap();
        assert_eq!(status.active.id, standard.id);
        let old_candidate = status
            .strategies
            .iter()
            .find(|strategy| strategy.id == promoted.id)
            .unwrap();
        assert_eq!(old_candidate.status, "retired");
        assert_eq!(latest_registry_verdict(&conn, dir), "rollback");

        // Rolling back again when already on standard is a safe no-op.
        let again = rollback_conn(&mut conn, dir).expect("rollback no-op");
        assert_eq!(again.id, standard.id);
    }

    #[test]
    fn auto_rollback_triggers_on_regression() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-regress";
        let standard = standard_for(&mut conn, dir);
        for idx in 0..2 {
            record_episode_conn(
                &mut conn,
                dir,
                None,
                &format!("good-{idx}"),
                &standard.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .unwrap();
        }
        seed_challenge(&mut conn, dir);
        let promoted = evolve_conn(&mut conn, dir)
            .unwrap()
            .promoted
            .expect("promoted");
        for idx in 0..24 {
            record_episode_conn(
                &mut conn,
                dir,
                None,
                &format!("bad-{idx}"),
                &promoted.id,
                "fix bug",
                "fix bug",
                &failed_signal(),
                "cargo test failed",
            )
            .unwrap();
            apply_evidence(
                &mut conn,
                dir,
                &format!("bad-{idx}"),
                "check",
                OutcomeVerdict::Failed,
                None,
            );
        }

        let report = evolve_conn(&mut conn, dir).expect("evolve auto rollback");
        assert!(report.auto_rolled_back);
        assert!(report.promoted.is_none());
        assert_eq!(report.baseline.as_ref().unwrap().name, "standard");
        assert!(report.message.contains("auto-rolled back"));
        let status = status_conn(&mut conn, dir).unwrap();
        assert_eq!(status.active.name, "standard");
        assert_eq!(latest_registry_verdict(&conn, dir), "auto_rollback");
    }

    #[test]
    fn scope_isolation_keeps_project_strategies_local() {
        let mut conn = test_conn();
        let dir_a = "C:/work/evo-scope-a";
        let dir_b = "C:/work/evo-scope-b";
        let standard_a = standard_for(&mut conn, dir_a);
        for idx in 0..2 {
            record_episode_conn(
                &mut conn,
                dir_a,
                None,
                &format!("a-{idx}"),
                &standard_a.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .unwrap();
        }
        seed_challenge(&mut conn, dir_a);
        let promoted_a = evolve_conn(&mut conn, dir_a)
            .unwrap()
            .promoted
            .expect("promoted in A");
        assert_eq!(
            select_strategy_conn(&mut conn, dir_a).unwrap().id,
            promoted_a.id
        );

        let selected_b = select_strategy_conn(&mut conn, dir_b).unwrap();
        assert_eq!(selected_b.name, "standard");
        assert_ne!(selected_b.id, promoted_a.id);
        assert_ne!(selected_b.scope, promoted_a.scope);
        let strategies_b = list_strategies_conn(&mut conn, dir_b).unwrap();
        assert!(strategies_b
            .iter()
            .all(|strategy| strategy.scope == selected_b.scope));
        assert!(strategies_b
            .iter()
            .all(|strategy| strategy.id != promoted_a.id));
        assert_eq!(status_conn(&mut conn, dir_b).unwrap().total_episodes, 0);

        // Episodes recorded in B are invisible to A.
        record_episode_conn(
            &mut conn,
            dir_b,
            None,
            "b-0",
            &selected_b.id,
            "goal",
            "context",
            &failed_signal(),
            "failed",
        )
        .unwrap();
        assert_eq!(list_episodes_conn(&mut conn, dir_a, 50).unwrap().len(), 10);
        assert_eq!(list_episodes_conn(&mut conn, dir_b, 50).unwrap().len(), 1);
    }

    #[test]
    fn file_backed_global_db_roundtrip() {
        let path = std::env::temp_dir().join(format!(
            "haru-evo-file-test-{}-{}.db",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let dir = "C:/work/evo-file";
        {
            let mut conn = open_connection_at(&path).expect("open file db");
            let standard = standard_for(&mut conn, dir);
            for idx in 0..2 {
                record_episode_conn(
                    &mut conn,
                    dir,
                    None,
                    &format!("file-session-{idx}"),
                    &standard.id,
                    "implement feature",
                    "implement feature",
                    &validated_signal(),
                    "cargo test passed",
                )
                .unwrap();
            }
            seed_challenge(&mut conn, dir);
            let report = evolve_conn(&mut conn, dir).unwrap();
            assert!(report.promoted.is_some());
        }
        {
            let mut conn = open_connection_at(&path).expect("reopen file db");
            let status = status_conn(&mut conn, dir).unwrap();
            assert_eq!(status.active.name, "careful-repair");
            assert_eq!(status.total_episodes, 10);
        }
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn strategy_update_event_name_matches_frontend_wire_name() {
        assert_eq!(EVO_STRATEGY_UPDATED_EVENT, "evo.strategy.updated");
        assert_eq!(
            crate::events::to_tauri_name(EVO_STRATEGY_UPDATED_EVENT),
            EVO_STRATEGY_UPDATED_WIRE_EVENT
        );
        assert_eq!(EVO_STRATEGY_UPDATED_WIRE_EVENT, "evo-strategy-updated");
    }

    #[test]
    fn strategy_update_payload_is_pure_and_carries_report_counts() {
        let update = EvoStrategyUpdate {
            kind: "promoted".to_string(),
            strategy_id: Some("strat-new".to_string()),
            strategy_name: Some("careful-repair".to_string()),
            previous_strategy_id: Some("strat-old".to_string()),
            previous_strategy_name: Some("standard".to_string()),
            generation: 2,
            bot_id: Some("bot-a".to_string()),
            genome: Some(builtin_genome("careful-repair")),
            benchmark_verdict: Some("promoted".to_string()),
            benchmark_message: Some("benchmark win: fitness 0.9000 vs baseline 0.8000".to_string()),
            message: "promoted 'careful-repair' over 'standard'".to_string(),
            validated_episodes: 3,
            episodes_considered: 5,
            promoted_count: 1,
            rejected_count: 2,
        };
        let payload = strategy_update_payload("C:/work/demo", &update, 1_700_000_000_000);
        assert_eq!(payload["scope"], "C:/work/demo");
        assert_eq!(payload["kind"], "promoted");
        assert_eq!(payload["strategy_id"], "strat-new");
        assert_eq!(payload["strategy_name"], "careful-repair");
        assert_eq!(payload["previous_strategy_id"], "strat-old");
        assert_eq!(payload["previous_strategy_name"], "standard");
        assert_eq!(payload["generation"], 2);
        assert_eq!(payload["bot_id"], "bot-a");
        assert_eq!(
            payload["genome"]["planning"]["strategy"],
            "investigate-plan-small-steps"
        );
        assert_eq!(
            payload["genome_summary"]["verification"]["strategy"],
            "focused"
        );
        assert_eq!(payload["benchmark_verdict"], "promoted");
        assert_eq!(payload["benchmark"]["verdict"], "promoted");
        assert_eq!(
            payload["benchmark_message"],
            "benchmark win: fitness 0.9000 vs baseline 0.8000"
        );
        assert_eq!(payload["message"], update.message);
        assert_eq!(payload["summary"], update.message);
        assert_eq!(payload["validated_episodes"], 3);
        assert_eq!(payload["episodes_considered"], 5);
        assert_eq!(payload["promoted_count"], 1);
        assert_eq!(payload["rejected_count"], 2);
        assert_eq!(payload["timestamp_ms"], 1_700_000_000_000_i64);

        let rejected = EvoStrategyUpdate {
            kind: "rejected".to_string(),
            strategy_id: Some("strat-old".to_string()),
            strategy_name: Some("standard".to_string()),
            previous_strategy_id: None,
            previous_strategy_name: None,
            generation: 1,
            bot_id: None,
            genome: Some(builtin_genome("standard")),
            benchmark_verdict: None,
            benchmark_message: None,
            message: "no promotion".to_string(),
            validated_episodes: 1,
            episodes_considered: 1,
            promoted_count: 0,
            rejected_count: 3,
        };
        let rejected_payload = strategy_update_payload("C:/work/demo", &rejected, 42);
        assert_eq!(rejected_payload["kind"], "rejected");
        assert!(rejected_payload["previous_strategy_id"].is_null());
        assert!(rejected_payload["previous_strategy_name"].is_null());
        assert!(rejected_payload["bot_id"].is_null());
        assert_eq!(rejected_payload["generation"], 1);
        assert_eq!(rejected_payload["rejected_count"], 3);
        assert_eq!(rejected_payload["timestamp_ms"], 42);
    }

    #[test]
    fn evolve_and_rollback_transitions_carry_strategy_update_metadata() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-update-meta";
        let standard = standard_for(&mut conn, dir);
        for idx in 0..2 {
            record_episode_conn(
                &mut conn,
                dir,
                None,
                &format!("meta-{idx}"),
                &standard.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .unwrap();
        }

        seed_challenge(&mut conn, dir);
        let (report, update) = evolve_conn_with_update(&mut conn, dir).expect("evolve");
        let promoted = report.promoted.as_ref().expect("promoted");
        assert_eq!(update.kind, "promoted");
        assert_eq!(update.strategy_id.as_deref(), Some(promoted.id.as_str()));
        assert_eq!(
            update.strategy_name.as_deref(),
            Some(promoted.name.as_str())
        );
        assert_eq!(
            update.previous_strategy_id.as_deref(),
            Some(standard.id.as_str())
        );
        assert_eq!(update.previous_strategy_name.as_deref(), Some("standard"));
        assert_eq!(update.validated_episodes, 6);
        assert_eq!(update.episodes_considered, 10);
        assert_eq!(update.promoted_count, 1);
        assert_eq!(update.rejected_count, report.rejected.len());
        assert_eq!(update.message, report.message);

        let (restored, transition) =
            rollback_conn_with_transition(&mut conn, dir).expect("rollback");
        assert_eq!(restored.id, standard.id);
        let transition = transition.expect("rollback changed active strategy");
        assert_eq!(transition.previous.id, promoted.id);
        assert_eq!(transition.validated_episodes, 6);
        assert_eq!(transition.episodes_considered, 10);
        let rollback_update = EvoStrategyUpdate {
            kind: "rolled_back".to_string(),
            strategy_id: Some(restored.id.clone()),
            strategy_name: Some(restored.name.clone()),
            previous_strategy_id: Some(transition.previous.id.clone()),
            previous_strategy_name: Some(transition.previous.name.clone()),
            generation: restored.generation,
            bot_id: restored.bot_id.clone(),
            genome: Some(restored.genome.clone()),
            benchmark_verdict: None,
            benchmark_message: None,
            message: format!(
                "rolled back from '{}' to '{}'",
                transition.previous.name, restored.name
            ),
            validated_episodes: transition.validated_episodes,
            episodes_considered: transition.episodes_considered,
            promoted_count: 0,
            rejected_count: 0,
        };
        let payload = strategy_update_payload(&report.scope, &rollback_update, 7);
        assert_eq!(payload["kind"], "rolled_back");
        assert_eq!(payload["strategy_name"], "standard");
        assert_eq!(payload["previous_strategy_name"], "careful-repair");
        assert_eq!(payload["validated_episodes"], 6);

        // A second rollback is a no-op and produces no transition/event.
        let (again, no_transition) =
            rollback_conn_with_transition(&mut conn, dir).expect("rollback no-op");
        assert_eq!(again.id, standard.id);
        assert!(no_transition.is_none());
    }

    #[test]
    fn schema_migration_adds_genome_columns_and_defaults_old_rows() {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(
            "CREATE TABLE haru_evo_strategies (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL,
                guidance TEXT NOT NULL,
                verify_before_done INTEGER NOT NULL DEFAULT 0,
                investigate_first INTEGER NOT NULL DEFAULT 0,
                max_continuation_nudges INTEGER NOT NULL DEFAULT 3,
                source TEXT NOT NULL DEFAULT 'builtin',
                scope TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'candidate',
                version INTEGER NOT NULL DEFAULT 1,
                score REAL NOT NULL DEFAULT 0.5,
                trials INTEGER NOT NULL DEFAULT 0,
                wins INTEGER NOT NULL DEFAULT 0,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            INSERT INTO haru_evo_strategies
                (id, name, description, guidance, verify_before_done, investigate_first,
                 max_continuation_nudges, source, scope, status, version, score, trials, wins,
                 created_at_ms, updated_at_ms)
            VALUES ('legacy-1', 'standard', 'legacy', 'legacy guidance', 1, 0, 3, 'builtin',
                    'legacy-scope', 'active', 1, 0.5, 0, 0, 10, 10);",
        )
        .expect("legacy schema");
        store::ensure_schema(&conn).expect("migrate schema");
        let columns: Vec<String> = {
            let mut stmt = conn
                .prepare("PRAGMA table_info(haru_evo_strategies)")
                .unwrap();
            let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
            rows.map(|row| row.unwrap()).collect()
        };
        for column in ["generation", "bot_id", "genome_json"] {
            assert!(columns.iter().any(|existing| existing == column));
        }
        let strategy = store::get_strategy(&conn, "legacy-1", "legacy-scope")
            .expect("read legacy")
            .expect("legacy row");
        assert_eq!(strategy.generation, 1);
        assert!(strategy.bot_id.is_none());
        assert_eq!(strategy.genome, EvoGenome::default());

        let skills_table: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'haru_evo_skills'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(skills_table, 1);
    }

    #[test]
    fn per_bot_selection_isolates_crew_strategies_and_evolution() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-bot-isolation";
        conn.execute_batch(
            "CREATE TABLE haru_crew_tasks (
                id TEXT PRIMARY KEY,
                bot_id TEXT NOT NULL,
                session_id TEXT,
                created_at_ms INTEGER
            );
            INSERT INTO haru_crew_tasks VALUES ('t1', 'bot-a', 'session-a', 1);
            INSERT INTO haru_crew_tasks VALUES ('t2', 'bot-b', 'session-b', 2);",
        )
        .expect("crew tasks table");

        let selected_a =
            select_strategy_for_session_conn(&mut conn, dir, "session-a").expect("select bot-a");
        assert_eq!(selected_a.bot_id.as_deref(), Some("bot-a"));
        assert!(selected_a.scope.contains("#bot:bot-a"));
        assert_eq!(selected_a.name, "standard");

        let selected_b =
            select_strategy_for_session_conn(&mut conn, dir, "session-b").expect("select bot-b");
        assert_eq!(selected_b.bot_id.as_deref(), Some("bot-b"));
        assert!(selected_b.scope.contains("#bot:bot-b"));
        assert_ne!(selected_a.id, selected_b.id);

        let project = select_strategy_for_session_conn(&mut conn, dir, "plain-session")
            .expect("select project");
        assert!(project.bot_id.is_none());
        assert_eq!(project.scope, store::normalize_scope(dir));
        assert_ne!(project.id, selected_a.id);

        // Episodes recorded for the bot strategy land in the bot scope, not the
        // project scope, even though record_episode is given the project dir.
        for idx in 0..2 {
            let episode = record_episode_conn(
                &mut conn,
                dir,
                Some("thread"),
                &format!("session-a-{idx}"),
                &selected_a.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .expect("record bot episode");
            assert_eq!(episode.strategy_id, selected_a.id);
        }
        assert_eq!(list_episodes_conn(&mut conn, dir, 50).unwrap().len(), 0);
        assert_eq!(
            store::list_episodes_for_scope(&conn, &selected_a.scope, 50)
                .unwrap()
                .len(),
            2
        );

        seed_challenge(&mut conn, &selected_a.scope);
        let bot_report = evolve_conn(&mut conn, &selected_a.scope).expect("evolve bot-a");
        let bot_promoted = bot_report.promoted.expect("bot-a promoted");
        assert_eq!(bot_promoted.bot_id.as_deref(), Some("bot-a"));
        assert_eq!(bot_promoted.generation, selected_a.generation + 1);
        assert_eq!(bot_promoted.name, "careful-repair");

        let again_a =
            select_strategy_for_session_conn(&mut conn, dir, "session-a").expect("reselect bot-a");
        assert_eq!(again_a.id, bot_promoted.id);
        let again_b =
            select_strategy_for_session_conn(&mut conn, dir, "session-b").expect("reselect bot-b");
        assert_eq!(again_b.id, selected_b.id);
        assert_eq!(again_b.name, "standard");
        let again_project = select_strategy_for_session_conn(&mut conn, dir, "plain-session")
            .expect("reselect project");
        assert_eq!(again_project.name, "standard");
        assert_eq!(again_project.generation, 1);

        let scopes = store::list_evolvable_scopes(&conn, &store::normalize_scope(dir))
            .expect("evolvable scopes");
        assert!(scopes.contains(&store::normalize_scope(dir)));
        assert!(scopes.contains(&selected_a.scope));
        assert!(scopes.contains(&selected_b.scope));
    }

    #[test]
    fn promotion_increments_generation_and_records_benchmark_verdict() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-generation";
        let standard = standard_for(&mut conn, dir);
        assert_eq!(standard.generation, 1);
        for idx in 0..2 {
            record_episode_conn(
                &mut conn,
                dir,
                None,
                &format!("gen-session-{idx}"),
                &standard.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .unwrap();
        }
        seed_challenge(&mut conn, dir);
        let report = evolve_conn(&mut conn, dir).expect("evolve");
        let promoted = report.promoted.expect("promoted");
        assert_eq!(promoted.generation, 2);
        assert_eq!(promoted.genome, builtin_genome("careful-repair"));
        let benchmark = report.benchmark.expect("benchmark summary");
        assert_eq!(benchmark.verdict, "promoted");
        assert!(benchmark.correctness_pass);
        assert!(benchmark.regression_pass);
        assert_eq!(benchmark.scenarios, benchmark::BENCHMARK_SCENARIOS.len());

        let diff_json: String = conn
            .query_row(
                "SELECT diff_json FROM haru_evo_registry WHERE scope = ?1 AND verdict = 'promoted' ORDER BY version DESC LIMIT 1",
                rusqlite::params![store::normalize_scope(dir)],
                |row| row.get(0),
            )
            .expect("promoted diff");
        let diff: serde_json::Value = serde_json::from_str(&diff_json).expect("diff json");
        assert_eq!(diff["benchmark"]["verdict"], "promoted");
        assert!(diff["benchmark_scenarios"].is_array());
        assert_eq!(diff["generation"], 2);

        let status = status_conn(&mut conn, dir).expect("status");
        assert_eq!(status.active.generation, 2);
        assert_eq_status_benchmark(status.benchmark);
    }

    fn assert_eq_status_benchmark(benchmark: Option<EvoBenchmarkSummary>) {
        let benchmark = benchmark.expect("status benchmark");
        assert_eq!(benchmark.verdict, "promoted");
        assert!(benchmark.scenarios > 0);
    }

    #[test]
    fn evaluate_genome_command_logic_reports_eligibility_and_regression() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-evaluate";
        let standard = standard_for(&mut conn, dir);
        for idx in 0..2 {
            record_episode_conn(
                &mut conn,
                dir,
                None,
                &format!("eval-session-{idx}"),
                &standard.id,
                "implement feature",
                "implement feature",
                &validated_signal(),
                "cargo test passed",
            )
            .unwrap();
        }
        let candidate_json = genome::genome_to_json(&builtin_genome("careful-repair"));
        let report =
            evaluate_genome_conn(&mut conn, dir, &candidate_json, Some(50)).expect("evaluate");
        assert!(report.eligible);
        assert!(report.correctness_pass);
        assert!(report.regression_pass);
        assert_eq!(report.verdict, "eligible");
        assert_eq!(report.validated_episodes, 2);
        assert_eq!(report.scenarios.len(), benchmark::BENCHMARK_SCENARIOS.len());
        assert!(report.candidate_fitness > report.baseline_fitness);
        assert_eq!(report.benchmark.verdict, "eligible");

        let mut regressed = builtin_genome("standard");
        regressed.verification.strategy = "off".to_string();
        regressed.verification.full_suite_fallback = false;
        regressed.skills.clear();
        let regressed_json = genome::genome_to_json(&regressed);
        let regressed_report = evaluate_genome_conn(&mut conn, dir, &regressed_json, None)
            .expect("evaluate regressed");
        assert!(!regressed_report.eligible);
        assert!(!regressed_report.regression_pass);
        assert_eq!(regressed_report.verdict, "regressed");

        assert!(evaluate_genome_conn(&mut conn, dir, "not json", None).is_err());
        assert!(evaluate_genome_conn(&mut conn, dir, "   ", None).is_err());
    }

    #[test]
    fn evolve_mines_and_shares_evidence_backed_skills() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-skills-mine";
        let standard = standard_for(&mut conn, dir);
        let signals = [
            (
                "m1",
                "fix bug in parser",
                EvoTurnSignal {
                    success: true,
                    verified: true,
                    had_error: true,
                    tool_calls: 9,
                    files_changed: 3,
                    ..Default::default()
                },
                "cargo test passed",
            ),
            (
                "m2",
                "implement feature",
                EvoTurnSignal {
                    success: true,
                    verified: true,
                    tool_calls: 5,
                    files_changed: 2,
                    ..Default::default()
                },
                "cargo test passed",
            ),
        ];
        let mut recorded_ids: Vec<String> = Vec::new();
        for (idx, (session, context, signal, evidence)) in signals.iter().enumerate() {
            let episode = record_episode_conn(
                &mut conn,
                dir,
                None,
                session,
                &standard.id,
                &format!("goal-{idx}"),
                context,
                signal,
                evidence,
            )
            .expect("record episode");
            recorded_ids.push(episode.id);
        }
        seed_challenge(&mut conn, dir);
        recorded_ids.extend(
            list_episodes_conn(&mut conn, dir, 20)
                .unwrap()
                .into_iter()
                .filter(|e| e.validated)
                .map(|e| e.id),
        );
        let report = evolve_conn(&mut conn, dir).expect("evolve");
        assert!(report.promoted.is_some());
        let scope = store::normalize_scope(dir);
        let skills = store::list_skills_for_scope(&conn, &scope).expect("skills");
        assert!(!skills.is_empty());
        let names: Vec<&str> = skills.iter().map(|skill| skill.name.as_str()).collect();
        assert!(names.contains(&"verify-before-finish"));
        assert!(names.contains(&"repair-failing-check"));
        for skill in &skills {
            assert!(skill.validated);
            assert!(skill.confidence > 0.0 && skill.confidence <= 1.0);
            assert!(!skill.source_episode_ids.is_empty());
            assert!(skill
                .source_episode_ids
                .iter()
                .all(|id| recorded_ids.iter().any(|recorded| recorded == id)));
        }
        let verify_skill = skills
            .iter()
            .find(|skill| skill.name == "verify-before-finish")
            .unwrap();
        let shared = skills::share_skill_conn(
            &conn,
            dir,
            &verify_skill.id,
            Some(vec!["bot-a".to_string()]),
        )
        .expect("share mined skill");
        assert!(shared.shared);
        let bot_skills = skills::list_skills_conn(&conn, dir, Some("bot-a")).expect("bot skills");
        assert_eq!(bot_skills.len(), 1);
        assert_eq!(bot_skills[0].name, "verify-before-finish");
        assert!(bot_skills[0].shared);
    }

    fn record_test_episode(
        conn: &mut Connection,
        dir: &str,
        session: &str,
        goal: &str,
        signal: &EvoTurnSignal,
        evidence: &str,
    ) -> EvoEpisode {
        let standard = standard_for(conn, dir);
        record_episode_conn(
            conn,
            dir,
            None,
            session,
            &standard.id,
            goal,
            "repair context",
            signal,
            evidence,
        )
        .expect("record episode")
    }

    fn apply_evidence(
        conn: &mut Connection,
        dir: &str,
        session: &str,
        key: &str,
        verdict: OutcomeVerdict,
        category: Option<FailureCategory>,
    ) -> EvoEpisode {
        let mut evidence = OutcomeEvidence::new(key, verdict);
        evidence.category = category;
        apply_outcome_evidence_conn(conn, dir, session, &evidence)
            .expect("apply evidence")
            .expect("session has an episode")
    }

    #[test]
    fn late_external_failure_revises_a_claimed_success_and_never_double_counts() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-ledger";
        let episode = record_test_episode(
            &mut conn,
            dir,
            "session-1",
            "repair lease expiry",
            &validated_signal(),
            "the agent's own check passed",
        );
        assert_eq!(episode.outcome, EpisodeOutcome::VerifiedSuccess);
        let strategy_id = episode.strategy_id.clone();
        let wins_before = store::get_strategy(&conn, &strategy_id, &store::normalize_scope(dir))
            .unwrap()
            .unwrap()
            .wins;
        assert_eq!(wins_before, 1);

        let revised = apply_evidence(
            &mut conn,
            dir,
            "session-1",
            "hidden:run-1:lease",
            OutcomeVerdict::Failed,
            Some(FailureCategory::BoundaryCondition),
        );
        assert_eq!(revised.outcome, EpisodeOutcome::FalseCompletion);
        assert!(!revised.validated);
        assert_eq!(
            list_episodes_conn(&mut conn, dir, 5).unwrap()[0].outcome,
            EpisodeOutcome::FalseCompletion
        );
        assert!(apply_outcome_evidence_conn(
            &mut conn,
            "other-project",
            "session-1",
            &OutcomeEvidence::new("wrong-project", OutcomeVerdict::Passed)
        )
        .is_err());
        assert_eq!(
            store::get_strategy(&conn, &strategy_id, &store::normalize_scope(dir))
                .unwrap()
                .unwrap()
                .wins,
            0
        );
        assert_eq!(
            store::count_outcome_evidence(&conn, &episode.id).unwrap(),
            1
        );

        // Same key again: no duplicate ledger row and no state change.
        let duplicate = apply_evidence(
            &mut conn,
            dir,
            "session-1",
            "hidden:run-1:lease",
            OutcomeVerdict::Failed,
            Some(FailureCategory::BoundaryCondition),
        );
        assert_eq!(duplicate.outcome, EpisodeOutcome::FalseCompletion);
        assert_eq!(
            store::count_outcome_evidence(&conn, &episode.id).unwrap(),
            1
        );

        // A later pass, even with a new key, cannot erase the false claim.
        let later = apply_evidence(
            &mut conn,
            dir,
            "session-1",
            "hidden:run-2:lease",
            OutcomeVerdict::Passed,
            None,
        );
        assert_eq!(later.outcome, EpisodeOutcome::FalseCompletion);
        assert_eq!(
            store::count_outcome_evidence(&conn, &episode.id).unwrap(),
            2
        );
    }

    #[test]
    fn external_pass_upgrades_an_unverified_episode() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-upgrade";
        let signal = EvoTurnSignal {
            success: false,
            verified: false,
            had_error: true,
            tool_calls: 3,
            ..Default::default()
        };
        let episode = record_test_episode(
            &mut conn,
            dir,
            "session-up",
            "fix parser",
            &signal,
            "attempted a repair",
        );
        assert_eq!(episode.outcome, EpisodeOutcome::Unverified);
        let passed = apply_evidence(
            &mut conn,
            dir,
            "session-up",
            "unit:run-1",
            OutcomeVerdict::Passed,
            None,
        );
        assert_eq!(passed.outcome, EpisodeOutcome::VerifiedSuccess);
        assert!(passed.validated);
    }

    #[test]
    fn a_failure_after_an_independent_pass_is_a_regression() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-regression";
        record_test_episode(
            &mut conn,
            dir,
            "session-reg",
            "repair parser",
            &validated_signal(),
            "claimed done",
        );
        apply_evidence(
            &mut conn,
            dir,
            "session-reg",
            "unit:run-1",
            OutcomeVerdict::Passed,
            None,
        );
        let regressed = apply_evidence(
            &mut conn,
            dir,
            "session-reg",
            "hidden:run-1",
            OutcomeVerdict::Failed,
            None,
        );
        assert_eq!(regressed.outcome, EpisodeOutcome::Regression);
        let later = apply_evidence(
            &mut conn,
            dir,
            "session-reg",
            "hidden:run-2",
            OutcomeVerdict::Passed,
            None,
        );
        assert_eq!(later.outcome, EpisodeOutcome::Regression);
    }

    #[test]
    fn infrastructure_failures_are_not_agent_failures_and_make_no_lessons() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-infra";
        record_test_episode(
            &mut conn,
            dir,
            "session-infra",
            "repair anything",
            &validated_signal(),
            "claimed done",
        );
        let outcome = apply_evidence(
            &mut conn,
            dir,
            "session-infra",
            "provider:run-1",
            OutcomeVerdict::Error,
            None,
        );
        // A provider failure is not evidence of success, so it cannot keep the
        // self-reported win alive...
        assert_eq!(outcome.outcome, EpisodeOutcome::InfrastructureFailure);
        assert!(!outcome.validated);
        let lessons = lessons::list_lessons(&conn, dir).expect("lessons");
        assert!(lessons.is_empty());
    }

    #[test]
    fn cross_project_sharing_is_opt_in() {
        let conn = test_conn();
        assert!(!store::cross_project_sharing(&conn).expect("default is off"));
        store::set_setting(&conn, store::SETTING_CROSS_PROJECT_SHARING, "true").expect("opt in");
        assert!(store::cross_project_sharing(&conn).expect("enabled"));
        store::set_setting(&conn, store::SETTING_CROSS_PROJECT_SHARING, "false").expect("opt out");
        assert!(!store::cross_project_sharing(&conn).expect("disabled"));
    }

    #[test]
    fn lessons_need_independent_sessions_and_transfer_globally_without_provenance() {
        let mut conn = test_conn();
        // Cross-project transfer is opt-in; this test exercises the opted-in path.
        store::set_setting(&conn, store::SETTING_CROSS_PROJECT_SHARING, "true").expect("opt in");
        let project_a = "C:/work/evo-project-a";
        let project_b = "C:/work/evo-project-b";
        let project_c = "C:/work/evo-project-c";

        for (dir, session) in [(project_a, "a-1"), (project_a, "a-2"), (project_b, "b-1")] {
            record_test_episode(
                &mut conn,
                dir,
                session,
                "repair concurrent cache",
                &validated_signal(),
                "claimed done",
            );
            apply_evidence(
                &mut conn,
                dir,
                session,
                "hidden:run:cache",
                OutcomeVerdict::Failed,
                Some(FailureCategory::Concurrency),
            );
        }

        // One session in B is not enough evidence to transfer globally.
        let before = lessons::list_lessons(&conn, project_c).expect("lessons before");
        assert!(before
            .iter()
            .all(|lesson| lesson.scope != "global"
                || lesson.category != FailureCategory::Concurrency));

        record_test_episode(
            &mut conn,
            project_b,
            "b-2",
            "repair concurrent cache",
            &validated_signal(),
            "claimed done",
        );
        apply_evidence(
            &mut conn,
            project_b,
            "b-2",
            "hidden:run:cache",
            OutcomeVerdict::Failed,
            Some(FailureCategory::Concurrency),
        );
        let global = lessons::list_lessons(&conn, project_c).expect("global lessons");
        let shared = global
            .iter()
            .find(|lesson| {
                lesson.scope == "global" && lesson.category == FailureCategory::Concurrency
            })
            .expect("promoted global concurrency lesson");
        assert_eq!(shared.project_count, 2);
        assert!(shared.source_episode_ids.is_empty());
        assert!(!shared.guidance_line().contains("evo-project"));
        assert!(!shared.guidance_line().contains(":/"));

        // Project C inherits the global lesson without any local episodes.
        let selected = select_strategy_conn(&mut conn, project_c).expect("select c");
        assert!(!selected.lessons.is_empty());
        let guidance = guidance_for(&selected);
        assert!(guidance.contains("Learned lessons"));
        assert!(guidance.contains("concurrency"));
        assert!(guidance.chars().count() <= MAX_GUIDANCE_CHARS);
    }

    #[test]
    fn model_lessons_transfer_across_projects_only_to_the_same_model() {
        let mut conn = test_conn();
        // Model-scope transfer is cross-project sharing: opt in explicitly.
        store::set_setting(&conn, store::SETTING_CROSS_PROJECT_SHARING, "true").expect("opt in");
        for (dir, session) in [
            ("C:/work/evo-model-a", "model-session-a"),
            ("C:/work/evo-model-b", "model-session-b"),
        ] {
            record_test_episode(
                &mut conn,
                dir,
                session,
                "repair concurrent cache",
                &validated_signal(),
                "claimed done",
            );
            let mut evidence = OutcomeEvidence::new("hidden:model", OutcomeVerdict::Failed);
            evidence.category = Some(FailureCategory::Concurrency);
            evidence.model = "subq-savant-1.4-free".to_string();
            apply_outcome_evidence_conn(&mut conn, dir, session, &evidence)
                .expect("apply model evidence")
                .expect("episode");
        }

        // One session per project: project lessons stay provisional, so only
        // the model scope can carry the lesson.
        let same = select_strategy_scoped_conn(
            &mut conn,
            "C:/work/evo-model-c",
            None,
            Some("subq-savant-1.4-free"),
        )
        .expect("select same model");
        assert!(same.lessons.iter().any(|line| line.contains("concurrency")));
        let other = select_strategy_scoped_conn(
            &mut conn,
            "C:/work/evo-model-d",
            None,
            Some("other-model"),
        )
        .expect("select other model");
        assert!(other
            .lessons
            .iter()
            .all(|line| !line.contains("concurrency")));

        let all = lessons::list_lessons(&conn, "C:/work/evo-model-c").expect("lessons");
        let scoped = all
            .iter()
            .find(|lesson| lesson.scope == "model:subq-savant-1.4-free")
            .expect("model lesson");
        assert_eq!(scoped.project_count, 2);
        assert!(scoped.source_episode_ids.is_empty());
    }

    #[test]
    fn legacy_validated_episodes_are_backfilled_as_verified_success() {
        let conn = Connection::open_in_memory().expect("memory");
        store::ensure_schema(&conn).expect("schema");
        conn.execute_batch(
            "ALTER TABLE haru_evo_outcomes DROP COLUMN model;
             ALTER TABLE haru_evo_episodes DROP COLUMN outcome;
             ALTER TABLE haru_evo_episodes DROP COLUMN outcome_updated_at_ms;",
        )
        .expect("simulate legacy schema");
        conn.execute(
            "INSERT INTO haru_evo_episodes
                (id, session_id, strategy_id, goal, context, success, verified, validated, evidence, created_at_ms)
             VALUES ('legacy', 'session', 'strategy', 'goal', 'context', 1, 1, 1, 'checked', 7)",
            [],
        )
        .expect("legacy row");
        store::ensure_schema(&conn).expect("migrate");
        conn.prepare("SELECT model FROM haru_evo_outcomes").unwrap();
        let episode = store::get_episode(&conn, "legacy")
            .expect("get legacy")
            .expect("legacy exists");
        assert_eq!(episode.outcome, EpisodeOutcome::VerifiedSuccess);
        assert_eq!(episode.created_at_ms, 7);
    }

    /// Record one failed run and give it independently failed ground truth,
    /// so the episode becomes a decisive loss for its strategy.
    fn record_loss(conn: &mut Connection, dir: &str, session: &str, strategy_id: &str, goal: &str) {
        record_episode_conn(
            conn,
            dir,
            None,
            session,
            strategy_id,
            goal,
            "repair context",
            &failed_signal(),
            "the run failed",
        )
        .expect("record failed episode");
        apply_evidence(
            conn,
            dir,
            session,
            &format!("hidden:{session}"),
            OutcomeVerdict::Failed,
            Some(FailureCategory::Verification),
        );
    }

    fn record_win(conn: &mut Connection, dir: &str, session: &str, strategy_id: &str, goal: &str) {
        record_episode_conn(
            conn,
            dir,
            None,
            session,
            strategy_id,
            goal,
            "repair context",
            &validated_signal(),
            "independent checks passed",
        )
        .expect("record validated episode");
        apply_evidence(conn, dir, session, "check", OutcomeVerdict::Passed, None);
    }

    fn seed_challenge(conn: &mut Connection, dir: &str) {
        let a = standard_for(conn, dir);
        let b = strategy_named(conn, dir, "careful-repair");
        for i in 0..4 {
            record_loss(conn, dir, &format!("baseline-{i}"), &a.id, "fix bug");
            record_win(conn, dir, &format!("candidate-{i}"), &b.id, "fix bug");
        }
    }

    fn strategy_named(conn: &mut Connection, dir: &str, name: &str) -> EvoStrategy {
        list_strategies_conn(conn, dir)
            .expect("strategies")
            .into_iter()
            .find(|strategy| strategy.name == name)
            .expect("strategy seeded")
    }

    #[test]
    fn bandit_keeps_active_without_scope_evidence() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-bandit-gate";
        let standard = standard_for(&mut conn, dir);
        record_win(&mut conn, dir, "gate-1", &standard.id, "fix bug");
        record_win(&mut conn, dir, "gate-2", &standard.id, "fix bug");
        let scope = store::normalize_scope(dir);
        let selected = maybe_explore_conn(
            &mut conn,
            &scope,
            Some("gate-3"),
            None,
            standard.clone(),
            "fix bug",
            "repair",
        )
        .expect("select");
        assert_eq!(selected.id, standard.id);
        let (total, explored) = store::count_selections(&conn, &scope).expect("selections");
        assert_eq!((total, explored), (1, 0));
    }

    #[test]
    fn bandit_explores_but_never_moves_the_active_pointer() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-bandit-live";
        let standard = standard_for(&mut conn, dir);
        let careful = strategy_named(&mut conn, dir, "careful-repair");
        for i in 0..8 {
            record_loss(&mut conn, dir, &format!("std-{i}"), &standard.id, "fix bug");
        }
        for i in 0..8 {
            record_win(&mut conn, dir, &format!("care-{i}"), &careful.id, "fix bug");
        }
        let scope = store::normalize_scope(dir);
        for i in 0..30 {
            let active = standard_for(&mut conn, dir);
            let selected = maybe_explore_conn(
                &mut conn,
                &scope,
                Some(&format!("explore-{i}")),
                None,
                active.clone(),
                "fix bug",
                "repair",
            )
            .expect("select");
            assert_eq!(selected.id, active.id);
        }
        let (active_id, _) = store::get_active_row(&conn, &scope)
            .expect("active row")
            .expect("active exists");
        assert_eq!(
            active_id, standard.id,
            "exploration must not move the pointer"
        );
        let (total, logged_explored) = store::count_selections(&conn, &scope).expect("selections");
        assert_eq!(total, 30);
        assert!(logged_explored > 0);
        assert!(store::get_canary(&conn, &scope).unwrap().is_none());
    }

    #[test]
    fn promote_arm_requires_bayesian_confidence_and_updates_the_pointer() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-promote";
        let standard = standard_for(&mut conn, dir);
        let careful = strategy_named(&mut conn, dir, "careful-repair");
        for i in 0..8 {
            record_loss(
                &mut conn,
                dir,
                &format!("p-std-{i}"),
                &standard.id,
                "fix bug",
            );
        }
        for i in 0..6 {
            record_win(
                &mut conn,
                dir,
                &format!("p-care-{i}"),
                &careful.id,
                "fix bug",
            );
        }
        let promoted = promote_arm_conn(&mut conn, dir, &careful.id).expect("promote");
        assert_eq!(promoted.id, careful.id);
        assert_eq!(promoted.status, "active");
        let scope = store::normalize_scope(dir);
        let (active_id, previous) = store::get_active_row(&conn, &scope)
            .expect("active row")
            .expect("active exists");
        assert_eq!(active_id, careful.id);
        assert_eq!(previous.as_deref(), Some(standard.id.as_str()));
        assert_eq!(latest_registry_verdict(&conn, dir), "promoted");
    }

    #[test]
    fn promote_arm_rejects_thin_or_marginal_evidence() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-promote-reject";
        let standard = standard_for(&mut conn, dir);
        let verify = strategy_named(&mut conn, dir, "verify-first");
        for i in 0..10 {
            record_win(
                &mut conn,
                dir,
                &format!("r-std-{i}"),
                &standard.id,
                "fix bug",
            );
        }
        // Two wins and two losses: enough trials for the gate, not enough
        // confidence against a 10/10 active arm.
        record_win(&mut conn, dir, "r-v-1", &verify.id, "fix bug");
        record_win(&mut conn, dir, "r-v-2", &verify.id, "fix bug");
        record_loss(&mut conn, dir, "r-v-3", &verify.id, "fix bug");
        record_loss(&mut conn, dir, "r-v-4", &verify.id, "fix bug");
        let error = promote_arm_conn(&mut conn, dir, &verify.id).expect_err("marginal");
        assert!(error.contains("insufficient confidence"), "{error}");

        let investigate = strategy_named(&mut conn, dir, "investigate-first");
        let error = promote_arm_conn(&mut conn, dir, &investigate.id).expect_err("no evidence");
        assert!(error.contains("insufficient evidence"), "{error}");
        let scope = store::normalize_scope(dir);
        let (active_id, _) = store::get_active_row(&conn, &scope)
            .expect("active row")
            .expect("active exists");
        assert_eq!(active_id, standard.id);
    }

    #[test]
    fn bandit_report_exposes_bounded_posteriors() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-bandit-report";
        let standard = standard_for(&mut conn, dir);
        for i in 0..6 {
            record_win(&mut conn, dir, &format!("b-{i}"), &standard.id, "fix bug");
        }
        record_loss(&mut conn, dir, "b-6", &standard.id, "fix bug");
        record_loss(&mut conn, dir, "b-7", &standard.id, "fix bug");
        let report = bandit_report_conn(&mut conn, dir, "fix bug", "repair").expect("report");
        assert_eq!(report.bucket, "repair");
        assert_eq!(report.decisive_episodes, 8);
        assert!(report.exploration_allowed);
        assert_eq!(report.arms.len(), 4);
        for arm in &report.arms {
            assert!(arm.lower_90 <= arm.posterior_mean + 1e-9);
            assert!(arm.posterior_mean <= arm.upper_90 + 1e-9);
            assert!((0.0..=1.0).contains(&arm.lower_90));
            assert!((0.0..=1.0).contains(&arm.upper_90));
        }
        let std = report
            .arms
            .iter()
            .find(|arm| arm.strategy_id == standard.id)
            .expect("standard arm");
        assert_eq!((std.trials, std.wins), (8, 6));
        assert_eq!((std.bucket_trials, std.bucket_wins), (8, 6));
    }

    #[test]
    fn crossover_creates_a_bounded_candidate() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-cross";
        let standard = standard_for(&mut conn, dir);
        let careful = strategy_named(&mut conn, dir, "careful-repair");
        let child = crossover_conn(&mut conn, dir, Some(&standard.id), Some(&careful.id))
            .expect("crossover");
        assert_eq!(child.source, "crossover");
        assert_eq!(child.genome, child.genome.normalized());
        assert_eq!(child.scope, store::normalize_scope(dir));
        // No evidenced sibling exists yet, and self-crossing is refused.
        assert!(crossover_conn(&mut conn, dir, None, None).is_err());
        assert!(crossover_conn(&mut conn, dir, Some(&standard.id), Some(&standard.id)).is_err());
    }

    #[test]
    fn canary_routes_bounded_traffic_and_stops_on_regression() {
        let mut conn = test_conn();
        let dir = "C:/work/evo-canary";
        let standard = standard_for(&mut conn, dir);
        let careful = strategy_named(&mut conn, dir, "careful-repair");
        let scope = store::normalize_scope(dir);
        assert!(canary_start_conn(&mut conn, dir, &careful.id, Some(f64::NAN)).is_err());
        assert_eq!(
            canary_start_conn(&mut conn, dir, &careful.id, None)
                .unwrap()
                .fraction,
            0.05
        );
        let canary = canary_start_conn(&mut conn, dir, &careful.id, Some(5.0)).expect("start");
        assert_eq!(canary.fraction, CANARY_MAX_FRACTION);
        assert!(canary_start_conn(&mut conn, dir, &standard.id, None).is_err());

        store::set_canary(&conn, &scope, &careful.id, 1.0, store::now_ms()).unwrap();
        let selected = maybe_explore_conn(
            &mut conn,
            &scope,
            Some("canary-1"),
            None,
            standard.clone(),
            "fix bug",
            "repair",
        )
        .expect("select");
        assert_eq!(selected.id, standard.id);
        assert!(store::get_canary(&conn, &scope).unwrap().is_none());
        let (active_id, _) = store::get_active_row(&conn, &scope).unwrap().unwrap();
        assert_eq!(
            active_id, standard.id,
            "the canary must not move the pointer"
        );

        // A canary that is credibly worse is stopped lazily at the next run.
        for i in 0..6 {
            record_loss(
                &mut conn,
                dir,
                &format!("c-loss-{i}"),
                &careful.id,
                "fix bug",
            );
            record_win(
                &mut conn,
                dir,
                &format!("c-win-{i}"),
                &standard.id,
                "fix bug",
            );
        }
        store::set_canary(&conn, &scope, &careful.id, 0.10, store::now_ms()).unwrap();
        let selected = maybe_explore_conn(
            &mut conn,
            &scope,
            Some("canary-2"),
            None,
            standard.clone(),
            "fix bug",
            "repair",
        )
        .expect("select");
        assert_eq!(selected.id, standard.id);
        assert!(store::get_canary(&conn, &scope).unwrap().is_none());

        let rows = list_selections_conn(&conn, dir, 10).expect("selections");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].active_strategy_id, standard.id);
    }

    #[test]
    fn auto_canary_policy_requires_confidence_and_trials() {
        let record = |id: &str, wins: u32, trials: u32| selection::ArmRecord {
            strategy_id: id.to_string(),
            bucket_trials: trials,
            bucket_wins: wins,
            trials,
            wins,
        };
        let decision = |chosen: &str, explored: bool| selection::Decision {
            bucket: "repair",
            chosen: chosen.to_string(),
            explored,
            samples: Vec::new(),
        };
        let strong = vec![record("a", 2, 8), record("b", 8, 8)];
        assert_eq!(
            auto_canary_target(&decision("b", true), &strong, "a"),
            Some("b".to_string())
        );
        // Not explored, or the incumbent was chosen: nothing to canary.
        assert_eq!(
            auto_canary_target(&decision("b", false), &strong, "a"),
            None
        );
        assert_eq!(
            auto_canary_target(&decision("a", false), &strong, "a"),
            None
        );
        // Too little evidence on the challenger.
        let thin = vec![record("a", 0, 8), record("b", 1, 1)];
        assert_eq!(auto_canary_target(&decision("b", true), &thin, "a"), None);
        // Too little evidence on the incumbent.
        let thin_active = vec![record("a", 1, 1), record("b", 8, 8)];
        assert_eq!(
            auto_canary_target(&decision("b", true), &thin_active, "a"),
            None
        );
        // Ambiguous evidence does not move traffic.
        let close = vec![record("a", 5, 10), record("b", 5, 10)];
        assert_eq!(auto_canary_target(&decision("b", true), &close, "a"), None);
    }
}
