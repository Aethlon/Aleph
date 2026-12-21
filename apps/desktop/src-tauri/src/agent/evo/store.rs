//! Additive SQLite storage for EVO. All tables live in the user-global HARU
//! database and are created with `CREATE TABLE IF NOT EXISTS` only; no
//! destructive migration is ever run. Every statement is parameterized.

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::engine::{
    builtin_genome, builtin_spec, MutationSpec, BUILTINS, MAX_EPISODES_PER_SCOPE,
    MAX_STRATEGIES_PER_SCOPE,
};
use super::genome::{genome_to_json, parse_genome_json};
use super::skills::EvoSkill;
use super::{EvoEpisode, EvoStrategy};

/// Separator between a normalized project scope and an optional Crew bot scope.
pub const SCOPE_BOT_SEPARATOR: &str = "#bot:";

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Global EVO settings live beside the learning data, not in a project scope.
pub const SETTING_CROSS_PROJECT_SHARING: &str = "cross_project_sharing";

pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT value FROM haru_evo_settings WHERE key = ?1",
        rusqlite::params![key],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| format!("evo setting get: {e}"))
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO haru_evo_settings (key, value, updated_at_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value,
            updated_at_ms = excluded.updated_at_ms",
        rusqlite::params![key, value, now_ms()],
    )
    .map_err(|e| format!("evo setting set: {e}"))?;
    Ok(())
}

/// Whether supported lessons may promote across project scopes and be served
/// from `global`/`model:` scopes. Off unless the person opted in.
pub fn cross_project_sharing(conn: &Connection) -> Result<bool, String> {
    Ok(get_setting(conn, SETTING_CROSS_PROJECT_SHARING)?.as_deref() == Some("true"))
}

fn normalize_project_scope(dir: &str) -> String {
    let raw = dir.trim();
    if raw.is_empty() || raw == "*" || raw.eq_ignore_ascii_case("global") {
        return "global".to_string();
    }
    let cleaned = crate::shell::strip_unc_prefix(PathBuf::from(raw));
    let resolved = std::fs::canonicalize(&cleaned)
        .map(crate::shell::strip_unc_prefix)
        .unwrap_or(cleaned);
    let mut normalized = resolved.to_string_lossy().replace('\\', "/");
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    #[cfg(windows)]
    {
        normalized = normalized.to_ascii_lowercase();
    }
    if normalized.is_empty() {
        "global".to_string()
    } else {
        normalized
    }
}

/// Normalize a project directory into an EVO scope. An empty path, `*`, or
/// `global` maps to the explicit `global` scope. Composite bot scopes keep
/// their bot id suffix (`<project>#bot:<id>`). Project-specific strategies are
/// stored under their own scope and are never looked up from another.
pub fn normalize_scope(dir: &str) -> String {
    let raw = dir.trim();
    if let Some((base, bot)) = raw.split_once(SCOPE_BOT_SEPARATOR) {
        let project = normalize_project_scope(base);
        let bot = bot.trim();
        if !bot.is_empty() {
            return format!("{project}{SCOPE_BOT_SEPARATOR}{bot}");
        }
        return project;
    }
    normalize_project_scope(raw)
}

/// Scope key for a project plus optional Crew bot id.
pub fn strategy_scope_key(dir: &str, bot_id: Option<&str>) -> String {
    let project = normalize_project_scope(dir);
    match bot_id.map(str::trim).filter(|bot| !bot.is_empty()) {
        Some(bot) => format!("{project}{SCOPE_BOT_SEPARATOR}{bot}"),
        None => project,
    }
}

/// Extract the bot id suffix from a composite scope key, if present.
pub fn bot_id_from_scope(scope: &str) -> Option<String> {
    scope
        .split_once(SCOPE_BOT_SEPARATOR)
        .map(|(_, bot)| bot.trim().to_string())
        .filter(|bot| !bot.is_empty())
}

/// Project portion of a scope key (strips any `#bot:` suffix).
pub fn project_scope_of(scope: &str) -> String {
    match scope.split_once(SCOPE_BOT_SEPARATOR) {
        Some((base, _)) => base.to_string(),
        None => scope.to_string(),
    }
}

pub fn builtin_strategy_id(scope: &str, name: &str) -> String {
    format!("builtin:{}:{}", crate::db::hash_path(scope), name)
}

pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_evo_strategies (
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
            updated_at_ms INTEGER NOT NULL,
            generation INTEGER NOT NULL DEFAULT 1,
            bot_id TEXT,
            genome_json TEXT NOT NULL DEFAULT '{}'
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_strategies_scope_status
            ON haru_evo_strategies(scope, status);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_haru_evo_strategies_scope_name_version
            ON haru_evo_strategies(scope, name, version);

        CREATE TABLE IF NOT EXISTS haru_evo_episodes (
            id TEXT PRIMARY KEY,
            thread_id TEXT,
            session_id TEXT NOT NULL,
            strategy_id TEXT NOT NULL,
            goal TEXT NOT NULL,
            context TEXT NOT NULL,
            success INTEGER NOT NULL DEFAULT 0,
            verified INTEGER NOT NULL DEFAULT 0,
            validated INTEGER NOT NULL DEFAULT 0,
            files_changed INTEGER NOT NULL DEFAULT 0,
            tool_calls INTEGER NOT NULL DEFAULT 0,
            had_error INTEGER NOT NULL DEFAULT 0,
            duration_ms INTEGER NOT NULL DEFAULT 0,
            evidence TEXT NOT NULL DEFAULT '',
            created_at_ms INTEGER NOT NULL,
            outcome TEXT NOT NULL DEFAULT 'unverified',
            outcome_updated_at_ms INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_episodes_strategy_created
            ON haru_evo_episodes(strategy_id, created_at_ms DESC);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_haru_evo_episodes_dedup
            ON haru_evo_episodes(session_id, strategy_id, goal);

        CREATE TABLE IF NOT EXISTS haru_evo_registry (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            version INTEGER NOT NULL,
            strategy_id TEXT NOT NULL,
            previous_strategy_id TEXT,
            diff_json TEXT NOT NULL,
            source_episodes_json TEXT NOT NULL,
            verdict TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_registry_scope_created
            ON haru_evo_registry(scope, created_at_ms DESC);

        CREATE TABLE IF NOT EXISTS haru_evo_active (
            scope TEXT PRIMARY KEY,
            strategy_id TEXT NOT NULL,
            previous_strategy_id TEXT,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS haru_evo_meta (
            scope TEXT PRIMARY KEY,
            last_report TEXT,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS haru_evo_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS haru_evo_outcomes (
            id TEXT PRIMARY KEY,
            episode_id TEXT NOT NULL,
            scope TEXT NOT NULL,
            evidence_key TEXT NOT NULL,
            verdict TEXT NOT NULL,
            category TEXT,
            model TEXT NOT NULL DEFAULT '',
            detail TEXT NOT NULL DEFAULT '',
            created_at_ms INTEGER NOT NULL,
            UNIQUE(episode_id, evidence_key)
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_outcomes_scope_created
            ON haru_evo_outcomes(scope, created_at_ms DESC);
        CREATE INDEX IF NOT EXISTS idx_haru_evo_outcomes_episode
            ON haru_evo_outcomes(episode_id);

        CREATE TABLE IF NOT EXISTS haru_evo_selections (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            session_id TEXT,
            bucket TEXT NOT NULL,
            active_strategy_id TEXT NOT NULL,
            chosen_strategy_id TEXT NOT NULL,
            explored INTEGER NOT NULL DEFAULT 0,
            samples_json TEXT NOT NULL DEFAULT '[]',
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_selections_scope_created
            ON haru_evo_selections(scope, created_at_ms DESC);

        CREATE TABLE IF NOT EXISTS haru_evo_canary (
            scope TEXT PRIMARY KEY,
            strategy_id TEXT NOT NULL,
            fraction REAL NOT NULL,
            started_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS haru_evo_lessons (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            category TEXT NOT NULL,
            lesson_key TEXT NOT NULL,
            trigger_text TEXT NOT NULL,
            strategy_text TEXT NOT NULL,
            confidence REAL NOT NULL DEFAULT 0.0,
            evidence_count INTEGER NOT NULL DEFAULT 0,
            project_count INTEGER NOT NULL DEFAULT 1,
            status TEXT NOT NULL DEFAULT 'provisional',
            source_episode_ids_json TEXT NOT NULL DEFAULT '[]',
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_haru_evo_lessons_scope_entry
            ON haru_evo_lessons(scope, category, lesson_key);
        CREATE INDEX IF NOT EXISTS idx_haru_evo_lessons_status_confidence
            ON haru_evo_lessons(status, confidence DESC);

        CREATE TABLE IF NOT EXISTS haru_evo_skills (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            bot_id TEXT,
            name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            content TEXT NOT NULL DEFAULT '',
            source_episode_ids_json TEXT NOT NULL DEFAULT '[]',
            confidence REAL NOT NULL DEFAULT 0.0,
            validated INTEGER NOT NULL DEFAULT 0,
            generation INTEGER NOT NULL DEFAULT 1,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            shared INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_skills_scope_confidence
            ON haru_evo_skills(scope, confidence DESC);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_haru_evo_skills_scope_name
            ON haru_evo_skills(scope, name);",
    )
    .map_err(|e| format!("evo schema: {e}"))?;

    // Additive migration for databases created before the structured genome
    // and per-Crew bot scope existed. Never destructive.
    let mut present: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(haru_evo_strategies)")
            .map_err(|e| format!("evo schema pragma: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("evo schema table_info: {e}"))?;
        while let Some(row) = rows
            .next()
            .map_err(|e| format!("evo schema table_info row: {e}"))?
        {
            present.insert(
                row.get::<_, String>(1)
                    .map_err(|e| format!("evo schema column name: {e}"))?,
            );
        }
    }
    for (name, decl) in [
        ("generation", "INTEGER NOT NULL DEFAULT 1"),
        ("bot_id", "TEXT"),
        ("genome_json", "TEXT NOT NULL DEFAULT '{}'"),
    ] {
        if !present.contains(name) {
            conn.execute(
                &format!("ALTER TABLE haru_evo_strategies ADD COLUMN {name} {decl}"),
                [],
            )
            .map_err(|e| format!("evo schema add column {name}: {e}"))?;
        }
    }

    if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('haru_evo_outcomes') WHERE name='model')", [], |r| r.get::<_,bool>(0))
        .map_err(|e| format!("evo model schema: {e}"))? {
        conn.execute("ALTER TABLE haru_evo_outcomes ADD COLUMN model TEXT NOT NULL DEFAULT ''", [])
            .map_err(|e| format!("evo add outcome model: {e}"))?;
    }
    // Additive migration for the ground-truth outcome ledger. Existing
    // episodes keep their prior meaning: a validated episode was a verified
    // success under the old self-report model.
    let mut episode_columns: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(haru_evo_episodes)")
            .map_err(|e| format!("evo episode schema pragma: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("evo episode schema table_info: {e}"))?;
        while let Some(row) = rows
            .next()
            .map_err(|e| format!("evo episode schema table_info row: {e}"))?
        {
            episode_columns.insert(
                row.get::<_, String>(1)
                    .map_err(|e| format!("evo episode schema column name: {e}"))?,
            );
        }
    }
    for (name, decl) in [
        ("outcome", "TEXT NOT NULL DEFAULT 'unverified'"),
        ("outcome_updated_at_ms", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !episode_columns.contains(name) {
            conn.execute(
                &format!("ALTER TABLE haru_evo_episodes ADD COLUMN {name} {decl}"),
                [],
            )
            .map_err(|e| format!("evo episode schema add column {name}: {e}"))?;
        }
    }
    conn.execute(
        "UPDATE haru_evo_episodes
         SET outcome = 'verified_success', outcome_updated_at_ms = created_at_ms
         WHERE validated = 1 AND outcome = 'unverified'",
        [],
    )
    .map_err(|e| format!("evo episode outcome backfill: {e}"))?;
    super::experiments::ensure_schema(conn)?;
    super::proposals::ensure_schema(conn)?;
    super::supervisor::ensure_schema(conn)?;
    super::classification::ensure_schema(conn)?;
    Ok(())
}

const STRATEGY_COLS: &str = "id, name, description, guidance, verify_before_done, investigate_first, max_continuation_nudges, source, scope, status, version, score, trials, wins, created_at_ms, updated_at_ms, generation, bot_id, genome_json";
const EPISODE_COLS: &str = "id, thread_id, session_id, strategy_id, goal, context, success, verified, validated, files_changed, tool_calls, had_error, duration_ms, evidence, created_at_ms, outcome";
const SKILL_COLS: &str = "id, scope, bot_id, name, description, content, source_episode_ids_json, confidence, validated, generation, created_at_ms, updated_at_ms, shared";

fn map_strategy(row: &rusqlite::Row<'_>) -> rusqlite::Result<EvoStrategy> {
    let genome_json: Option<String> = row.get("genome_json").ok();
    let bot_id: Option<String> = row.get("bot_id").ok().flatten();
    let generation = row
        .get::<_, Option<i64>>("generation")
        .ok()
        .flatten()
        .unwrap_or(1)
        .max(1);
    Ok(EvoStrategy {
        id: row.get("id")?,
        name: row.get("name")?,
        description: row.get("description")?,
        guidance: row.get("guidance")?,
        verify_before_done: row.get::<_, i64>("verify_before_done")? != 0,
        investigate_first: row.get::<_, i64>("investigate_first")? != 0,
        max_continuation_nudges: row.get::<_, i64>("max_continuation_nudges")?.max(0) as u32,
        generation,
        bot_id,
        genome: parse_genome_json(genome_json.as_deref().unwrap_or("{}")),
        lessons: Vec::new(),
        source: row.get("source")?,
        scope: row.get("scope")?,
        status: row.get("status")?,
        version: row.get("version")?,
        score: row.get("score")?,
        trials: row.get::<_, i64>("trials")?.max(0) as u32,
        wins: row.get::<_, i64>("wins")?.max(0) as u32,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_skill(row: &rusqlite::Row<'_>) -> rusqlite::Result<EvoSkill> {
    let source_json: String = row
        .get::<_, Option<String>>("source_episode_ids_json")
        .ok()
        .flatten()
        .unwrap_or_else(|| "[]".to_string());
    let source_episode_ids: Vec<String> = serde_json::from_str(&source_json).unwrap_or_default();
    Ok(EvoSkill {
        id: row.get("id")?,
        scope: row.get("scope")?,
        bot_id: row.get("bot_id")?,
        name: row.get("name")?,
        description: row.get("description")?,
        content: row.get("content")?,
        source_episode_ids,
        confidence: row.get("confidence")?,
        validated: row.get::<_, i64>("validated")? != 0,
        generation: row
            .get::<_, Option<i64>>("generation")
            .ok()
            .flatten()
            .unwrap_or(1)
            .max(1),
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        shared: row.get::<_, i64>("shared")? != 0,
    })
}

fn map_episode(row: &rusqlite::Row<'_>) -> rusqlite::Result<EvoEpisode> {
    Ok(EvoEpisode {
        id: row.get("id")?,
        thread_id: row.get("thread_id")?,
        session_id: row.get("session_id")?,
        strategy_id: row.get("strategy_id")?,
        goal: row.get("goal")?,
        context: row.get("context")?,
        success: row.get::<_, i64>("success")? != 0,
        verified: row.get::<_, i64>("verified")? != 0,
        validated: row.get::<_, i64>("validated")? != 0,
        files_changed: row.get::<_, i64>("files_changed")?.max(0) as usize,
        tool_calls: row.get::<_, i64>("tool_calls")?.max(0) as u32,
        had_error: row.get::<_, i64>("had_error")? != 0,
        duration_ms: row.get::<_, i64>("duration_ms")?.max(0) as u64,
        evidence: row.get("evidence")?,
        created_at_ms: row.get("created_at_ms")?,
        outcome: row
            .get::<_, Option<String>>("outcome")
            .ok()
            .flatten()
            .and_then(|value| super::outcome::EpisodeOutcome::parse(&value))
            .unwrap_or_default(),
    })
}

pub fn insert_builtin(
    conn: &Connection,
    scope: &str,
    name: &str,
    status: &str,
    now: i64,
) -> Result<(), String> {
    let spec = builtin_spec(name).ok_or_else(|| format!("unknown builtin strategy: {name}"))?;
    let id = builtin_strategy_id(scope, spec.name);
    let bot_id = bot_id_from_scope(scope);
    let genome = builtin_genome(spec.name);
    conn.execute(
        "INSERT OR IGNORE INTO haru_evo_strategies (id, name, description, guidance, verify_before_done, investigate_first, max_continuation_nudges, source, scope, status, version, score, trials, wins, created_at_ms, updated_at_ms, generation, bot_id, genome_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'builtin', ?8, ?9, 1, 0.5, 0, 0, ?10, ?10, 1, ?11, ?12)",
        params![
            id,
            spec.name,
            spec.description,
            spec.guidance,
            spec.verify_before_done as i64,
            spec.investigate_first as i64,
            spec.max_continuation_nudges as i64,
            scope,
            status,
            now,
            bot_id,
            genome_to_json(&genome),
        ],
    )
    .map_err(|e| format!("evo seed strategy: {e}"))?;
    Ok(())
}

/// Seed the four built-ins lazily when the scope has no strategies yet, and
/// make `standard` the default active strategy.
pub fn ensure_scope_seeded(conn: &mut Connection, scope: &str, now: i64) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("evo seed begin: {e}"))?;
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM haru_evo_strategies WHERE scope = ?1",
            params![scope],
            |row| row.get(0),
        )
        .map_err(|e| format!("evo seed count: {e}"))?;
    if count == 0 {
        for spec in BUILTINS {
            let status = if spec.name == "standard" {
                "active"
            } else {
                "candidate"
            };
            insert_builtin(&tx, scope, spec.name, status, now)?;
        }
        let standard_id = builtin_strategy_id(scope, "standard");
        tx.execute(
            "INSERT OR IGNORE INTO haru_evo_active (scope, strategy_id, previous_strategy_id, updated_at_ms)
             VALUES (?1, ?2, NULL, ?3)",
            params![scope, standard_id, now],
        )
        .map_err(|e| format!("evo seed active: {e}"))?;
    }
    tx.commit().map_err(|e| format!("evo seed commit: {e}"))?;
    Ok(())
}

pub fn ensure_standard_strategy(
    conn: &Connection,
    scope: &str,
    now: i64,
) -> Result<EvoStrategy, String> {
    let id = builtin_strategy_id(scope, "standard");
    if let Some(existing) = get_strategy(conn, &id, scope)? {
        return Ok(existing);
    }
    insert_builtin(conn, scope, "standard", "active", now)?;
    get_strategy(conn, &id, scope)?
        .ok_or_else(|| "failed to create standard EVO strategy".to_string())
}

pub fn get_strategy(
    conn: &Connection,
    id: &str,
    scope: &str,
) -> Result<Option<EvoStrategy>, String> {
    let sql =
        format!("SELECT {STRATEGY_COLS} FROM haru_evo_strategies WHERE id = ?1 AND scope = ?2");
    conn.query_row(&sql, params![id, scope], map_strategy)
        .optional()
        .map_err(|e| format!("evo get strategy: {e}"))
}

pub fn get_strategy_any_scope(conn: &Connection, id: &str) -> Result<Option<EvoStrategy>, String> {
    let sql = format!("SELECT {STRATEGY_COLS} FROM haru_evo_strategies WHERE id = ?1");
    conn.query_row(&sql, params![id], map_strategy)
        .optional()
        .map_err(|e| format!("evo get strategy any scope: {e}"))
}

pub fn get_strategy_by_name_latest(
    conn: &Connection,
    scope: &str,
    name: &str,
) -> Result<Option<EvoStrategy>, String> {
    let sql = format!(
        "SELECT {STRATEGY_COLS} FROM haru_evo_strategies
         WHERE scope = ?1 AND name = ?2
         ORDER BY version DESC, created_at_ms DESC, id DESC LIMIT 1"
    );
    conn.query_row(&sql, params![scope, name], map_strategy)
        .optional()
        .map_err(|e| format!("evo get strategy by name: {e}"))
}

pub fn list_strategies_for_scope(
    conn: &Connection,
    scope: &str,
) -> Result<Vec<EvoStrategy>, String> {
    let sql = format!(
        "SELECT {STRATEGY_COLS} FROM haru_evo_strategies WHERE scope = ?1
         ORDER BY CASE status WHEN 'active' THEN 0 WHEN 'candidate' THEN 1 ELSE 2 END,
                  score DESC, trials DESC, version DESC, name ASC, id ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("evo list strategies: {e}"))?;
    let rows = stmt
        .query_map(params![scope], map_strategy)
        .map_err(|e| format!("evo list strategies query: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("evo list strategies row: {e}"))?);
    }
    Ok(out)
}

pub fn count_strategies_for_scope(conn: &Connection, scope: &str) -> Result<usize, String> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM haru_evo_strategies WHERE scope = ?1",
            params![scope],
            |row| row.get(0),
        )
        .map_err(|e| format!("evo count strategies: {e}"))?;
    Ok(count.max(0) as usize)
}

pub fn set_strategy_status(
    conn: &Connection,
    id: &str,
    scope: &str,
    status: &str,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "UPDATE haru_evo_strategies SET status = ?1, updated_at_ms = ?2
         WHERE id = ?3 AND scope = ?4",
        params![status, now, id, scope],
    )
    .map_err(|e| format!("evo set strategy status: {e}"))?;
    Ok(())
}

pub fn get_active_row(
    conn: &Connection,
    scope: &str,
) -> Result<Option<(String, Option<String>)>, String> {
    conn.query_row(
        "SELECT strategy_id, previous_strategy_id FROM haru_evo_active WHERE scope = ?1",
        params![scope],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )
    .optional()
    .map_err(|e| format!("evo active row: {e}"))
}

pub fn update_active_row(
    conn: &Connection,
    scope: &str,
    strategy_id: &str,
    previous_strategy_id: Option<&str>,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO haru_evo_active (scope, strategy_id, previous_strategy_id, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(scope) DO UPDATE SET
            strategy_id = excluded.strategy_id,
            previous_strategy_id = excluded.previous_strategy_id,
            updated_at_ms = excluded.updated_at_ms",
        params![scope, strategy_id, previous_strategy_id, now],
    )
    .map_err(|e| format!("evo update active: {e}"))?;
    Ok(())
}

/// Look up an existing active strategy for `scope` without seeding anything.
/// Repairs the active row/status if a strategy exists but the pointer drifted.
/// Returns `None` for a scope that has never been seeded/evolved.
pub fn try_active_strategy(
    conn: &mut Connection,
    scope: &str,
) -> Result<Option<EvoStrategy>, String> {
    let scope = normalize_scope(scope);
    ensure_schema(conn)?;
    let now = now_ms();

    let active_sql = "SELECT s.* FROM haru_evo_active a
         JOIN haru_evo_strategies s ON s.id = a.strategy_id AND s.scope = a.scope
         WHERE a.scope = ?1";
    let existing = conn
        .query_row(active_sql, params![scope], map_strategy)
        .optional()
        .map_err(|e| format!("evo active join: {e}"))?;
    if let Some(mut strategy) = existing {
        if strategy.status != "active" {
            set_strategy_status(conn, &strategy.id, &scope, "active", now)?;
            strategy.status = "active".to_string();
            strategy.updated_at_ms = now;
        }
        return Ok(Some(strategy));
    }

    let fallback_sql = format!(
        "SELECT {STRATEGY_COLS} FROM haru_evo_strategies
         WHERE scope = ?1 AND status = 'active'
         ORDER BY score DESC, trials DESC, version DESC, id ASC LIMIT 1"
    );
    let fallback = conn
        .query_row(&fallback_sql, params![scope], map_strategy)
        .optional()
        .map_err(|e| format!("evo active fallback: {e}"))?;
    if let Some(mut strategy) = fallback {
        update_active_row(conn, &scope, &strategy.id, None, now)?;
        if strategy.status != "active" {
            strategy.status = "active".to_string();
        }
        return Ok(Some(strategy));
    }
    Ok(None)
}

/// Resolve the active strategy for a scope, repairing missing/inconsistent
/// active rows deterministically. Only strategies in `scope` are considered;
/// project-specific strategies can never leak into another scope.
pub fn get_active_strategy(conn: &mut Connection, scope: &str) -> Result<EvoStrategy, String> {
    let scope = normalize_scope(scope);
    let now = now_ms();
    ensure_scope_seeded(conn, &scope, now)?;
    if let Some(strategy) = try_active_strategy(conn, &scope)? {
        return Ok(strategy);
    }
    let mut standard = ensure_standard_strategy(conn, &scope, now)?;
    set_strategy_status(conn, &standard.id, &scope, "active", now)?;
    standard.status = "active".to_string();
    standard.updated_at_ms = now;
    update_active_row(conn, &scope, &standard.id, None, now)?;
    Ok(standard)
}

pub fn get_episode(conn: &Connection, id: &str) -> Result<Option<EvoEpisode>, String> {
    let sql = format!("SELECT {EPISODE_COLS} FROM haru_evo_episodes WHERE id = ?1");
    conn.query_row(&sql, params![id], map_episode)
        .optional()
        .map_err(|e| format!("evo get episode: {e}"))
}

/// Insert or update one episode keyed by `(session_id, strategy_id, goal)` so
/// retries in the same session never double-count trials/wins.
pub fn upsert_episode(conn: &Connection, episode: &EvoEpisode) -> Result<EvoEpisode, String> {
    let existing_id: Option<String> = conn
        .query_row(
            "SELECT id FROM haru_evo_episodes
             WHERE session_id = ?1 AND strategy_id = ?2 AND goal = ?3",
            params![episode.session_id, episode.strategy_id, episode.goal],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("evo episode lookup: {e}"))?;

    if let Some(id) = existing_id {
        conn.execute(
            "UPDATE haru_evo_episodes SET
                thread_id = ?1, context = ?2, success = ?3, verified = ?4, validated = ?5,
                files_changed = ?6, tool_calls = ?7, had_error = ?8, duration_ms = ?9, evidence = ?10
             , outcome = ?12 WHERE id = ?11 AND NOT EXISTS
                (SELECT 1 FROM haru_evo_outcomes WHERE episode_id = ?11)",
            params![
                episode.thread_id,
                episode.context,
                episode.success as i64,
                episode.verified as i64,
                episode.validated as i64,
                episode.files_changed as i64,
                episode.tool_calls as i64,
                episode.had_error as i64,
                episode.duration_ms as i64,
                episode.evidence,
                id,
                episode.outcome.as_str(),
            ],
        )
        .map_err(|e| format!("evo episode update: {e}"))?;
        return get_episode(conn, &id)?
            .ok_or_else(|| "updated EVO episode disappeared".to_string());
    }

    conn.execute(
        "INSERT INTO haru_evo_episodes (id, thread_id, session_id, strategy_id, goal, context, success, verified, validated, files_changed, tool_calls, had_error, duration_ms, evidence, created_at_ms, outcome, outcome_updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?15)",
        params![
            episode.id,
            episode.thread_id,
            episode.session_id,
            episode.strategy_id,
            episode.goal,
            episode.context,
            episode.success as i64,
            episode.verified as i64,
            episode.validated as i64,
            episode.files_changed as i64,
            episode.tool_calls as i64,
            episode.had_error as i64,
            episode.duration_ms as i64,
            episode.evidence,
            episode.created_at_ms,
            episode.outcome.as_str(),
        ],
    )
    .map_err(|e| format!("evo episode insert: {e}"))?;
    get_episode(conn, &episode.id)?.ok_or_else(|| "inserted EVO episode disappeared".to_string())
}

/// Append one ground-truth observation. The unique key makes repeated
/// delivery of the same evidence a no-op; returns whether a row was inserted.
pub fn insert_outcome_evidence(
    conn: &Connection,
    id: &str,
    episode_id: &str,
    scope: &str,
    evidence_key: &str,
    verdict: &str,
    category: Option<&str>,
    model: &str,
    detail: &str,
    now: i64,
) -> Result<bool, String> {
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO haru_evo_outcomes
                (id, episode_id, scope, evidence_key, verdict, category, model, detail, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                episode_id,
                scope,
                evidence_key,
                verdict,
                category,
                model,
                detail,
                now
            ],
        )
        .map_err(|e| format!("evo outcome insert: {e}"))?;
    Ok(changed > 0)
}

/// Apply an effective outcome to an episode. A pass upgrades the claim fields;
/// a failure only clears validation, so the original self-report stays
/// auditable next to the ground truth.
pub fn apply_episode_outcome(
    conn: &Connection,
    episode_id: &str,
    outcome: super::outcome::EpisodeOutcome,
    now: i64,
) -> Result<(), String> {
    let passed = outcome == super::outcome::EpisodeOutcome::VerifiedSuccess;
    conn.execute(
        "UPDATE haru_evo_episodes SET
            outcome = ?1,
            outcome_updated_at_ms = ?2,
            validated = ?3,
            success = CASE WHEN ?4 THEN 1 ELSE success END,
            verified = CASE WHEN ?4 THEN 1 ELSE verified END,
            evidence = CASE WHEN ?4 AND TRIM(evidence) = '' THEN 'external verification passed' ELSE evidence END
         WHERE id = ?5",
        params![outcome.as_str(), now, i64::from(passed), i64::from(passed), episode_id],
    )
    .map_err(|e| format!("evo outcome apply: {e}"))?;
    Ok(())
}

pub fn latest_episode_for_session(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<EvoEpisode>, String> {
    let sql = format!(
        "SELECT {EPISODE_COLS} FROM haru_evo_episodes
         WHERE session_id = ?1 ORDER BY created_at_ms DESC, id DESC LIMIT 1"
    );
    conn.query_row(&sql, params![session_id], map_episode)
        .optional()
        .map_err(|e| format!("evo episode by session: {e}"))
}

pub fn count_outcome_evidence(conn: &Connection, episode_id: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM haru_evo_outcomes WHERE episode_id = ?1",
        params![episode_id],
        |row| row.get(0),
    )
    .map_err(|e| format!("evo outcome count: {e}"))
}

/// Whether independent evidence ever confirmed this episode. A self-reported
/// success is not enough to call a later failure a regression.
pub fn has_passed_outcome(conn: &Connection, episode_id: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM haru_evo_outcomes WHERE episode_id = ?1 AND verdict = 'passed')",
        params![episode_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|found| found != 0)
    .map_err(|e| format!("evo outcome passed check: {e}"))
}

pub fn prune_scope_episodes(conn: &Connection, scope: &str) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM haru_evo_episodes WHERE id IN (
            SELECT e.id FROM haru_evo_episodes e
            JOIN haru_evo_strategies s ON s.id = e.strategy_id
            WHERE s.scope = ?1
            ORDER BY e.created_at_ms DESC, e.id DESC
            LIMIT -1 OFFSET ?2
         )",
        params![scope, MAX_EPISODES_PER_SCOPE],
    )
    .map_err(|e| format!("evo prune episodes: {e}"))
}

pub fn recompute_strategy_stats(
    conn: &Connection,
    strategy_id: &str,
    now: i64,
) -> Result<(), String> {
    let (trials, wins): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN (outcome = 'verified_success'
                                      OR (outcome = 'unverified' AND validated=1 AND success=1 AND verified=1))
                                      AND TRIM(evidence) <> '' THEN 1 ELSE 0 END), 0)
             FROM haru_evo_episodes WHERE strategy_id = ?1
               AND (outcome NOT IN ('cancelled', 'infrastructure_failure', 'unverified')
                    OR (outcome = 'unverified' AND validated = 1 AND success = 1
                        AND verified = 1 AND TRIM(evidence) <> ''))",
            params![strategy_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("evo strategy stats: {e}"))?;
    let trials = trials.max(0) as u32;
    let wins = wins.max(0) as u32;
    let score = (wins as f64 + 1.0) / (trials as f64 + 2.0);
    conn.execute(
        "UPDATE haru_evo_strategies SET trials = ?1, wins = ?2, score = ?3, updated_at_ms = ?4
         WHERE id = ?5",
        params![trials as i64, wins as i64, score, now, strategy_id],
    )
    .map_err(|e| format!("evo strategy stats update: {e}"))?;
    Ok(())
}

pub fn recompute_scope_stats(conn: &Connection, scope: &str, now: i64) -> Result<(), String> {
    let ids: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT id FROM haru_evo_strategies WHERE scope = ?1")
            .map_err(|e| format!("evo scope stats prepare: {e}"))?;
        let rows = stmt
            .query_map(params![scope], |row| row.get::<_, String>(0))
            .map_err(|e| format!("evo scope stats query: {e}"))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row.map_err(|e| format!("evo scope stats row: {e}"))?);
        }
        ids
    };
    for id in ids {
        recompute_strategy_stats(conn, &id, now)?;
    }
    Ok(())
}

pub fn list_episodes_for_scope(
    conn: &Connection,
    scope: &str,
    limit: usize,
) -> Result<Vec<EvoEpisode>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT e.id, e.thread_id, e.session_id, e.strategy_id, e.goal, e.context, e.success,
                e.verified, e.validated, e.files_changed, e.tool_calls, e.had_error, e.duration_ms,
                e.evidence, e.created_at_ms, e.outcome
         FROM haru_evo_episodes e
         JOIN haru_evo_strategies s ON s.id = e.strategy_id
         WHERE s.scope = ?1
         ORDER BY e.created_at_ms DESC, e.id DESC
         LIMIT ?2"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("evo list episodes: {e}"))?;
    let rows = stmt
        .query_map(params![scope, limit as i64], map_episode)
        .map_err(|e| format!("evo list episodes query: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("evo list episodes row: {e}"))?);
    }
    Ok(out)
}

pub fn count_episodes_for_scope(conn: &Connection, scope: &str) -> Result<(usize, usize), String> {
    let (total, validated): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN e.validated = 1 AND e.success = 1 AND e.verified = 1
                                      AND TRIM(e.evidence) <> '' THEN 1 ELSE 0 END), 0)
             FROM haru_evo_episodes e
             JOIN haru_evo_strategies s ON s.id = e.strategy_id
             WHERE s.scope = ?1",
            params![scope],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("evo count episodes: {e}"))?;
    Ok((total.max(0) as usize, validated.max(0) as usize))
}

pub fn episode_ids_for_scope(
    conn: &Connection,
    scope: &str,
    limit: usize,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT e.id FROM haru_evo_episodes e
             JOIN haru_evo_strategies s ON s.id = e.strategy_id
             WHERE s.scope = ?1
             ORDER BY e.created_at_ms DESC, e.id DESC
             LIMIT ?2",
        )
        .map_err(|e| format!("evo episode ids: {e}"))?;
    let rows = stmt
        .query_map(params![scope, limit as i64], |row| row.get::<_, String>(0))
        .map_err(|e| format!("evo episode ids query: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("evo episode ids row: {e}"))?);
    }
    Ok(out)
}

pub fn insert_registry_row(
    conn: &Connection,
    scope: &str,
    strategy_id: &str,
    previous_strategy_id: Option<&str>,
    diff_json: &str,
    source_episodes_json: &str,
    verdict: &str,
    now: i64,
) -> Result<i64, String> {
    let version: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM haru_evo_registry WHERE scope = ?1",
            params![scope],
            |row| row.get(0),
        )
        .map_err(|e| format!("evo registry version: {e}"))?;
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO haru_evo_registry (id, scope, version, strategy_id, previous_strategy_id, diff_json, source_episodes_json, verdict, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            scope,
            version,
            strategy_id,
            previous_strategy_id,
            diff_json,
            source_episodes_json,
            verdict,
            now,
        ],
    )
    .map_err(|e| format!("evo registry insert: {e}"))?;
    Ok(version)
}

/// One durable registry row (promotion, rejection, rollback, or auto-rollback).
#[derive(Debug, Clone)]
pub struct RegistryRow {
    pub id: String,
    pub scope: String,
    pub version: i64,
    pub strategy_id: String,
    pub previous_strategy_id: Option<String>,
    pub diff_json: String,
    pub source_episodes_json: String,
    pub verdict: String,
    pub created_at_ms: i64,
}

/// Newest-first history rows for one normalized scope.
pub fn list_registry_for_scope(
    conn: &Connection,
    scope: &str,
    limit: usize,
) -> Result<Vec<RegistryRow>, String> {
    let scope = normalize_scope(scope);
    let limit = limit.clamp(1, 100) as i64;
    let mut stmt = conn
        .prepare(
            "SELECT id, scope, version, strategy_id, previous_strategy_id,
                    diff_json, source_episodes_json, verdict, created_at_ms
             FROM haru_evo_registry
             WHERE scope = ?1
             ORDER BY version DESC, created_at_ms DESC
             LIMIT ?2",
        )
        .map_err(|e| format!("evo registry history prepare: {e}"))?;
    let rows = stmt
        .query_map(params![scope, limit], |row| {
            Ok(RegistryRow {
                id: row.get(0)?,
                scope: row.get(1)?,
                version: row.get(2)?,
                strategy_id: row.get(3)?,
                previous_strategy_id: row.get(4)?,
                diff_json: row.get(5)?,
                source_episodes_json: row.get(6)?,
                verdict: row.get(7)?,
                created_at_ms: row.get(8)?,
            })
        })
        .map_err(|e| format!("evo registry history query: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("evo registry history row: {e}"))
}

pub fn get_last_report(conn: &Connection, scope: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT last_report FROM haru_evo_meta WHERE scope = ?1",
        params![scope],
        |row| row.get::<_, Option<String>>(0),
    )
    .optional()
    .map(|value| value.flatten())
    .map_err(|e| format!("evo last report: {e}"))
}

pub fn set_last_report(
    conn: &Connection,
    scope: &str,
    report: &str,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO haru_evo_meta (scope, last_report, updated_at_ms)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(scope) DO UPDATE SET
            last_report = excluded.last_report,
            updated_at_ms = excluded.updated_at_ms",
        params![scope, report, now],
    )
    .map_err(|e| format!("evo set last report: {e}"))?;
    Ok(())
}

/// Find an existing candidate for a mutation spec, or create the next version.
/// Returns `None` when the strategy cap is reached or the proposal targets the
/// currently active baseline. Candidate generation stays at the baseline
/// generation until a promotion increments it.
pub fn resolve_or_create_candidate(
    conn: &Connection,
    scope: &str,
    spec: &MutationSpec,
    baseline: &EvoStrategy,
    now: i64,
) -> Result<Option<EvoStrategy>, String> {
    let scope = normalize_scope(scope);
    let genome_json = genome_to_json(&spec.genome);
    let generation = baseline.generation.max(1);
    if let Some(existing) = get_strategy_by_name_latest(conn, &scope, &spec.name)? {
        match existing.status.as_str() {
            "candidate" if genome_to_json(&existing.genome) != genome_json => {
                // Trials belong to an immutable genome, even for the same parent pair.
                if count_strategies_for_scope(conn, &scope)? >= MAX_STRATEGIES_PER_SCOPE {
                    return Ok(None);
                }
                return insert_candidate(conn, &scope, spec, existing.version + 1, baseline, now)
                    .map(Some);
            }
            "candidate" => {
                conn.execute(
                    "UPDATE haru_evo_strategies SET
                        description = ?1, guidance = ?2, verify_before_done = ?3,
                        investigate_first = ?4, max_continuation_nudges = ?5,
                        source = ?6, updated_at_ms = ?7, genome_json = ?8,
                        generation = ?9, bot_id = COALESCE(bot_id, ?10)
                     WHERE id = ?11 AND scope = ?12",
                    params![
                        spec.description,
                        spec.guidance,
                        spec.verify_before_done as i64,
                        spec.investigate_first as i64,
                        spec.max_continuation_nudges as i64,
                        spec.source,
                        now,
                        genome_json,
                        generation,
                        baseline.bot_id,
                        existing.id,
                        scope,
                    ],
                )
                .map_err(|e| format!("evo candidate update: {e}"))?;
                return get_strategy(conn, &existing.id, &scope);
            }
            "active" => {
                if existing.id == baseline.id {
                    return Ok(None);
                }
                return Ok(None);
            }
            _ => {
                if count_strategies_for_scope(conn, &scope)? >= MAX_STRATEGIES_PER_SCOPE {
                    return Ok(None);
                }
                let version = existing.version + 1;
                return insert_candidate(conn, &scope, spec, version, baseline, now).map(Some);
            }
        }
    }
    if count_strategies_for_scope(conn, &scope)? >= MAX_STRATEGIES_PER_SCOPE {
        return Ok(None);
    }
    insert_candidate(conn, &scope, spec, 1, baseline, now).map(Some)
}

fn insert_candidate(
    conn: &Connection,
    scope: &str,
    spec: &MutationSpec,
    version: i64,
    baseline: &EvoStrategy,
    now: i64,
) -> Result<EvoStrategy, String> {
    let id = uuid::Uuid::new_v4().to_string();
    let bot_id = baseline.bot_id.clone().or_else(|| bot_id_from_scope(scope));
    conn.execute(
        "INSERT INTO haru_evo_strategies (id, name, description, guidance, verify_before_done, investigate_first, max_continuation_nudges, source, scope, status, version, score, trials, wins, created_at_ms, updated_at_ms, generation, bot_id, genome_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'candidate', ?10, 0.5, 0, 0, ?11, ?11, ?12, ?13, ?14)",
        params![
            id,
            spec.name,
            spec.description,
            spec.guidance,
            spec.verify_before_done as i64,
            spec.investigate_first as i64,
            spec.max_continuation_nudges as i64,
            spec.source,
            scope,
            version,
            now,
            baseline.generation.max(1),
            bot_id,
            genome_to_json(&spec.genome),
        ],
    )
    .map_err(|e| format!("evo candidate insert: {e}"))?;
    get_strategy(conn, &id, scope)?.ok_or_else(|| "inserted EVO candidate disappeared".to_string())
}

/// Promote a strategy to active and advance its generation.
pub fn promote_strategy(
    conn: &Connection,
    id: &str,
    scope: &str,
    generation: i64,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "UPDATE haru_evo_strategies SET status = 'active', generation = ?1, updated_at_ms = ?2
         WHERE id = ?3 AND scope = ?4",
        params![generation.max(1), now, id, scope],
    )
    .map_err(|e| format!("evo promote strategy: {e}"))?;
    Ok(())
}

/// Project scope plus every bot scope belonging to that project, project first.
pub fn list_evolvable_scopes(
    conn: &Connection,
    project_scope: &str,
) -> Result<Vec<String>, String> {
    let project_scope = normalize_scope(project_scope);
    ensure_schema(conn)?;
    let prefix = format!("{project_scope}{SCOPE_BOT_SEPARATOR}");
    let prefix_len = prefix.chars().count() as i64;
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT scope FROM haru_evo_strategies
             WHERE scope = ?1 OR substr(scope, 1, ?2) = ?3
             ORDER BY CASE WHEN scope = ?1 THEN 0 ELSE 1 END, scope ASC
             LIMIT 64",
        )
        .map_err(|e| format!("evo list scopes prepare: {e}"))?;
    let rows = stmt
        .query_map(params![project_scope, prefix_len, prefix], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| format!("evo list scopes query: {e}"))?;
    let mut scopes = Vec::new();
    for row in rows {
        scopes.push(row.map_err(|e| format!("evo list scopes row: {e}"))?);
    }
    if !scopes.iter().any(|scope| scope == &project_scope) {
        scopes.insert(0, project_scope);
    }
    Ok(scopes)
}

/// Read-only defensive lookup of the Crew bot id for a session from
/// `haru_crew_tasks`. Missing table/column or query errors resolve to `None`.
pub fn lookup_session_bot_id(conn: &Connection, session_id: &str) -> Option<String> {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        return None;
    }
    let has_table: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'haru_crew_tasks'",
            [],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    has_table?;
    conn.query_row(
        "SELECT bot_id FROM haru_crew_tasks
         WHERE session_id = ?1 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
        params![session_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .map(|bot_id| bot_id.trim().to_string())
    .filter(|bot_id| !bot_id.is_empty())
}

/// Latest registry diff JSON that carries a benchmark summary for this scope.
pub fn latest_registry_benchmark_json(
    conn: &Connection,
    scope: &str,
) -> Result<Option<String>, String> {
    let scope = normalize_scope(scope);
    let mut stmt = conn
        .prepare(
            "SELECT diff_json FROM haru_evo_registry
             WHERE scope = ?1 ORDER BY version DESC, created_at_ms DESC LIMIT 64",
        )
        .map_err(|e| format!("evo registry benchmark prepare: {e}"))?;
    let rows = stmt
        .query_map(params![scope], |row| row.get::<_, String>(0))
        .map_err(|e| format!("evo registry benchmark query: {e}"))?;
    for row in rows {
        let diff = row.map_err(|e| format!("evo registry benchmark row: {e}"))?;
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&diff) {
            if let Some(benchmark) = value.get("benchmark") {
                if !benchmark.is_null() {
                    return Ok(Some(benchmark.to_string()));
                }
            }
        }
    }
    Ok(None)
}

fn map_skill_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EvoSkill> {
    map_skill(row)
}

pub fn get_skill_by_id(conn: &Connection, id: &str) -> Result<Option<EvoSkill>, String> {
    let sql = format!("SELECT {SKILL_COLS} FROM haru_evo_skills WHERE id = ?1");
    conn.query_row(&sql, params![id], map_skill_row)
        .optional()
        .map_err(|e| format!("evo get skill: {e}"))
}

pub fn get_skill_by_scope_and_name(
    conn: &Connection,
    scope: &str,
    name: &str,
) -> Result<Option<EvoSkill>, String> {
    let sql = format!("SELECT {SKILL_COLS} FROM haru_evo_skills WHERE scope = ?1 AND name = ?2");
    conn.query_row(&sql, params![scope, name], map_skill_row)
        .optional()
        .map_err(|e| format!("evo get skill by name: {e}"))
}

pub fn list_skills_for_scope(conn: &Connection, scope: &str) -> Result<Vec<EvoSkill>, String> {
    let scope = normalize_scope(scope);
    let sql = format!(
        "SELECT {SKILL_COLS} FROM haru_evo_skills WHERE scope = ?1
         ORDER BY confidence DESC, updated_at_ms DESC, name ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("evo list skills prepare: {e}"))?;
    let rows = stmt
        .query_map(params![scope], map_skill_row)
        .map_err(|e| format!("evo list skills query: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("evo list skills row: {e}"))?);
    }
    Ok(out)
}

pub fn count_skills_for_scope(conn: &Connection, scope: &str) -> Result<usize, String> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM haru_evo_skills WHERE scope = ?1",
            params![scope],
            |row| row.get(0),
        )
        .map_err(|e| format!("evo count skills: {e}"))?;
    Ok(count.max(0) as usize)
}

fn skill_source_json(ids: &[String]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string())
}

/// Insert or update a skill keyed by `(scope, name)`. Enforces the per-scope
/// cap by evicting the lowest-confidence skill before inserting a new one.
pub fn upsert_skill(
    conn: &Connection,
    skill: &EvoSkill,
    now: i64,
) -> Result<Option<EvoSkill>, String> {
    let scope = normalize_scope(&skill.scope);
    let source_json = skill_source_json(&skill.source_episode_ids);
    let existing_id: Option<String> = conn
        .query_row(
            "SELECT id FROM haru_evo_skills WHERE scope = ?1 AND name = ?2 LIMIT 1",
            params![scope, skill.name],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("evo skill lookup: {e}"))?;
    if let Some(id) = existing_id {
        conn.execute(
            "UPDATE haru_evo_skills SET
                bot_id = ?1, description = ?2, content = ?3, source_episode_ids_json = ?4,
                confidence = ?5, validated = ?6, generation = ?7, updated_at_ms = ?8,
                shared = CASE WHEN shared = 1 OR ?9 != 0 THEN 1 ELSE 0 END
             WHERE id = ?10",
            params![
                skill.bot_id,
                skill.description,
                skill.content,
                source_json,
                skill.confidence,
                skill.validated as i64,
                skill.generation.max(1),
                now,
                skill.shared as i64,
                id,
            ],
        )
        .map_err(|e| format!("evo skill update: {e}"))?;
        return get_skill_by_id(conn, &id);
    }

    let count = count_skills_for_scope(conn, &scope)?;
    if count >= super::skills::MAX_SKILLS_PER_SCOPE {
        conn.execute(
            "DELETE FROM haru_evo_skills WHERE id = (
                SELECT id FROM haru_evo_skills WHERE scope = ?1
                ORDER BY confidence ASC, updated_at_ms ASC, name DESC LIMIT 1
             )",
            params![scope],
        )
        .map_err(|e| format!("evo skill cap evict: {e}"))?;
    }

    let id = if skill.id.trim().is_empty() {
        uuid::Uuid::new_v4().to_string()
    } else {
        skill.id.clone()
    };
    conn.execute(
        "INSERT INTO haru_evo_skills (id, scope, bot_id, name, description, content, source_episode_ids_json, confidence, validated, generation, created_at_ms, updated_at_ms, shared)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            id,
            scope,
            skill.bot_id,
            skill.name,
            skill.description,
            skill.content,
            source_json,
            skill.confidence,
            skill.validated as i64,
            skill.generation.max(1),
            if skill.created_at_ms > 0 {
                skill.created_at_ms
            } else {
                now
            },
            now,
            skill.shared as i64,
        ],
    )
    .map_err(|e| format!("evo skill insert: {e}"))?;
    get_skill_by_id(conn, &id)
}

pub fn set_skill_shared(conn: &Connection, id: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE haru_evo_skills SET shared = 1, updated_at_ms = ?1 WHERE id = ?2",
        params![now, id],
    )
    .map_err(|e| format!("evo share skill update: {e}"))?;
    Ok(())
}

/// Persist one contextual-bandit selection decision for observability. Keeps
/// the newest 500 rows per scope; the ledger is diagnostic, never an input to
/// scoring.
pub fn insert_selection(
    conn: &Connection,
    scope: &str,
    session_id: Option<&str>,
    bucket: &str,
    active_strategy_id: &str,
    chosen_strategy_id: &str,
    explored: bool,
    samples_json: &str,
    now: i64,
) -> Result<(), String> {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO haru_evo_selections (id, scope, session_id, bucket, active_strategy_id,
            chosen_strategy_id, explored, samples_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            scope,
            session_id,
            bucket,
            active_strategy_id,
            chosen_strategy_id,
            explored as i64,
            samples_json,
            now
        ],
    )
    .map_err(|e| format!("evo selection insert: {e}"))?;
    conn.execute(
        "DELETE FROM haru_evo_selections WHERE scope = ?1 AND id NOT IN (
            SELECT id FROM haru_evo_selections WHERE scope = ?1
            ORDER BY created_at_ms DESC, id DESC LIMIT 500)",
        params![scope],
    )
    .map_err(|e| format!("evo selection prune: {e}"))?;
    Ok(())
}

/// Count persisted selections for a scope, and how many explored an
/// alternative arm. Used by tests and status reporting.
pub fn count_selections(conn: &Connection, scope: &str) -> Result<(u32, u32), String> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(explored), 0) FROM haru_evo_selections WHERE scope = ?1",
        params![scope],
        |row| {
            Ok((
                row.get::<_, i64>(0)?.max(0) as u32,
                row.get::<_, i64>(1)?.max(0) as u32,
            ))
        },
    )
    .map_err(|e| format!("evo selection count: {e}"))
}

/// Recurring independently-verified failure categories for a scope, most
/// frequent first. Only categories recorded on failed or timed-out verdicts
/// are returned; infrastructure errors carry no category evidence.
pub fn recent_failed_categories(
    conn: &Connection,
    scope: &str,
    limit: usize,
) -> Result<Vec<(String, u32)>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare(
            "SELECT o.category, COUNT(DISTINCT e.session_id)
             FROM haru_evo_outcomes o JOIN haru_evo_episodes e ON e.id=o.episode_id
             WHERE o.scope = ?1 AND o.verdict IN ('failed', 'timeout')
             AND o.category IS NOT NULL AND o.category <> 'unknown'
             GROUP BY o.category HAVING COUNT(DISTINCT e.session_id) >= 2
             ORDER BY 2 DESC, MAX(o.created_at_ms) DESC
             LIMIT ?2",
        )
        .map_err(|e| format!("evo failed categories prepare: {e}"))?;
    let rows = stmt
        .query_map(params![scope, limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?.max(0) as u32,
            ))
        })
        .map_err(|e| format!("evo failed categories query: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("evo failed categories row: {e}"))?);
    }
    Ok(out)
}

/// One live canary: a candidate receiving a fraction of real traffic in a
/// scope until its evidence is good enough to promote or bad enough to stop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvoCanary {
    pub scope: String,
    pub strategy_id: String,
    pub fraction: f64,
    pub started_at_ms: i64,
}

pub fn get_canary(conn: &Connection, scope: &str) -> Result<Option<EvoCanary>, String> {
    conn.query_row(
        "SELECT scope, strategy_id, fraction, started_at_ms FROM haru_evo_canary WHERE scope = ?1",
        params![scope],
        |row| {
            Ok(EvoCanary {
                scope: row.get(0)?,
                strategy_id: row.get(1)?,
                fraction: row.get(2)?,
                started_at_ms: row.get(3)?,
            })
        },
    )
    .optional()
    .map_err(|e| format!("evo canary get: {e}"))
}

pub fn set_canary(
    conn: &Connection,
    scope: &str,
    strategy_id: &str,
    fraction: f64,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO haru_evo_canary (scope, strategy_id, fraction, started_at_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(scope) DO UPDATE SET strategy_id = excluded.strategy_id,
            fraction = excluded.fraction, started_at_ms = excluded.started_at_ms",
        params![scope, strategy_id, fraction.clamp(0.0, 1.0), now],
    )
    .map_err(|e| format!("evo canary set: {e}"))?;
    Ok(())
}

pub fn clear_canary(conn: &Connection, scope: &str) -> Result<bool, String> {
    conn.execute(
        "DELETE FROM haru_evo_canary WHERE scope = ?1",
        params![scope],
    )
    .map(|rows| rows > 0)
    .map_err(|e| format!("evo canary clear: {e}"))
}
