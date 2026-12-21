//! Evidence-backed lessons and cross-project learning for EVO.
//!
//! A lesson is a curated, category-level instruction mined from episodes whose
//! ground-truth outcome was a failure. Lessons never store episode text, goals,
//! evidence payloads, repository paths or prompts: only a fixed catalog entry,
//! counters, a confidence and (in project scopes) source episode ids.
//!
//! Scope model: project and bot scopes learn locally; a lesson observed in at
//! least two independent project scopes is promoted to the `global` scope with
//! no source ids. Global lessons are shared with every project, which is the
//! only cross-project transfer path.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use super::outcome::{EpisodeOutcome, FailureCategory};
use super::store;

/// Hard cap on persisted lessons per scope.
pub const MAX_LESSONS_PER_SCOPE: i64 = 128;
/// Bound on source episode ids retained per project lesson.
pub const MAX_LESSON_SOURCE_EPISODES: usize = 32;
/// Independent sessions needed before a lesson may shape guidance.
pub const LESSON_SUPPORTED_EVIDENCE: u32 = 2;
/// Independent sessions needed before a lesson is treated as validated.
pub const LESSON_VALIDATED_EVIDENCE: u32 = 3;
/// Independent project scopes needed before a lesson becomes global.
pub const LESSON_GLOBAL_PROJECTS: u32 = 2;
/// Lessons injected into one prompt's guidance.
pub const MAX_LESSONS_IN_GUIDANCE: usize = 3;
/// Characters kept per injected lesson.
pub const MAX_LESSON_GUIDANCE_CHARS: usize = 220;
/// Scope prefix for lessons learned across projects by one model.
pub const MODEL_SCOPE_PREFIX: &str = "model:";

/// Scope key for model-level lessons. Empty or unusable ids return `None`.
pub fn model_scope(model: &str) -> Option<String> {
    let model = super::outcome::sanitize_model(model);
    if model.is_empty() {
        None
    } else {
        Some(format!("{MODEL_SCOPE_PREFIX}{model}"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvoLesson {
    pub id: String,
    pub scope: String,
    pub category: FailureCategory,
    pub key: String,
    pub trigger: String,
    pub strategy: String,
    pub confidence: f64,
    pub evidence_count: u32,
    pub project_count: u32,
    pub status: String,
    pub source_episode_ids: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl EvoLesson {
    pub fn is_shareable(&self) -> bool {
        self.status != "provisional"
    }

    /// One bounded line safe to inject into guidance.
    pub fn guidance_line(&self) -> String {
        let line = format!("[{}] {}", self.category.as_str(), self.strategy);
        if line.chars().count() <= MAX_LESSON_GUIDANCE_CHARS {
            return line;
        }
        let mut out: String = line.chars().take(MAX_LESSON_GUIDANCE_CHARS - 1).collect();
        out.push('…');
        out
    }
}

/// Fixed catalog: category -> (stable key, trigger, instruction).
///
/// Instructions are deliberately general engineering practice. They contain no
/// project-specific facts and are the only text a lesson can ever carry.
pub fn catalog(category: FailureCategory) -> (&'static str, &'static str, &'static str) {
    use FailureCategory as C;
    match category {
        C::BoundaryCondition => (
            "boundary-check",
            "A limit, expiry, index or range is involved.",
            "State whether each limit is inclusive or exclusive, and test immediately before, at and after it.",
        ),
        C::RequirementOmission => (
            "contract-enumeration",
            "A written contract lists several required behaviors.",
            "Enumerate every requirement from the contract, check each one explicitly, and report any that remain unmet.",
        ),
        C::Concurrency => (
            "interleaving-review",
            "Work can run concurrently or be cancelled.",
            "Reason about interleavings: ownership, atomicity, cancellation, retries and stale writers before claiming a fix.",
        ),
        C::StateManagement => (
            "atomic-state",
            "State is mutated, persisted or replayed.",
            "Guarantee atomic state transitions: preserve prior state on failure, avoid aliasing caller data, and make replays idempotent.",
        ),
        C::Verification => (
            "independent-verification",
            "The result depends on tests or checks.",
            "Verify with independent checks against the original contract, not only tests written alongside the implementation.",
        ),
        C::PrematureCompletion => (
            "evidence-before-claim",
            "The task is about to be reported complete.",
            "Do not claim completion until every acceptance check has actually passed; cite the observed result for each claim.",
        ),
        C::ToolMisuse => (
            "verify-tool-result",
            "A tool or command result is used as evidence.",
            "Read the full tool result and its exit status before relying on it; never treat a launched command as a successful one.",
        ),
        C::Efficiency => (
            "measure-tool-pressure",
            "The run repeats reads or broad scans.",
            "Batch related reads, narrow the search before repeating it, and stop once the needed evidence is in hand.",
        ),
        C::Recovery => (
            "bounded-recovery",
            "An approach has already failed.",
            "After one failure diagnose, after two change approach, and after three reconsider assumptions instead of retrying the same call.",
        ),
        C::ContextLoss => (
            "re-read-constraints",
            "The conversation was long or compacted.",
            "Re-read the original constraints and acceptance criteria before continuing after a long or compacted context.",
        ),
        C::Planning => (
            "dependency-order",
            "Several dependent steps are planned.",
            "Order work by real dependencies, keep each step verifiable, and stop when the plan no longer matches the evidence.",
        ),
        C::Unknown => (
            "grounded-diagnosis",
            "The failure cause is not yet classified.",
            "Reproduce the failure, identify its root cause from evidence, and only then change code.",
        ),
    }
}

pub fn confidence_for(evidence_count: u32) -> f64 {
    let n = f64::from(evidence_count);
    ((n / (n + 2.0)) * 1_000_000.0).round() / 1_000_000.0
}

pub fn status_for(evidence_count: u32) -> &'static str {
    if evidence_count >= LESSON_VALIDATED_EVIDENCE {
        "validated"
    } else if evidence_count >= LESSON_SUPPORTED_EVIDENCE {
        "supported"
    } else {
        "provisional"
    }
}

fn lesson_id(scope: &str, category: FailureCategory, key: &str) -> String {
    if scope == "global" {
        format!("lesson:global:{}:{key}", category.as_str())
    } else {
        format!(
            "lesson:{}:{}:{key}",
            crate::db::hash_path(scope),
            category.as_str()
        )
    }
}

fn source_ids_json(ids: &[String]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string())
}

fn parse_source_ids(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(json).unwrap_or_default()
}

/// Category for an episode: the latest ledger category, else a conservative
/// fallback from the outcome itself.
fn category_for(outcome: EpisodeOutcome, hint: Option<&str>) -> FailureCategory {
    hint.and_then(FailureCategory::parse)
        .filter(|category| *category != FailureCategory::Unknown)
        .unwrap_or(match outcome {
            EpisodeOutcome::FalseCompletion => FailureCategory::PrematureCompletion,
            EpisodeOutcome::VerificationFailed | EpisodeOutcome::Regression => {
                FailureCategory::Verification
            }
            EpisodeOutcome::Timeout => FailureCategory::Recovery,
            EpisodeOutcome::UserCorrected => FailureCategory::RequirementOmission,
            _ => FailureCategory::Unknown,
        })
}

/// Mine failure episodes of one scope into lessons. Evidence is counted per
/// independent session, so a retry inside the same session cannot inflate it.
/// Existing lessons are monotonic: counts never decrease, source ids merge.
pub fn extract_for_scope(conn: &Connection, scope: &str, now: i64) -> Result<usize, String> {
    let scope = store::normalize_scope(scope);
    let mut stmt = conn
        .prepare(
            "SELECT e.id, e.session_id, e.outcome, o.category
             FROM haru_evo_episodes e
             JOIN haru_evo_strategies s ON s.id = e.strategy_id
             LEFT JOIN haru_evo_outcomes o ON o.episode_id = e.id
             WHERE s.scope = ?1
               AND e.outcome IN ('false_completion','verification_failed','regression','user_corrected')
             ORDER BY e.created_at_ms DESC, e.id DESC",
        )
        .map_err(|e| format!("evo lesson query: {e}"))?;
    let rows = stmt
        .query_map(params![scope], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| format!("evo lesson rows: {e}"))?;

    struct Evidence {
        sessions: BTreeSet<String>,
        episodes: Vec<String>,
    }
    let mut grouped: BTreeMap<FailureCategory, Evidence> = BTreeMap::new();
    let mut seen_episodes: BTreeSet<String> = BTreeSet::new();
    for row in rows {
        let (episode_id, session_id, outcome, hint) =
            row.map_err(|e| format!("evo lesson row: {e}"))?;
        // One episode may have several ledger rows; count it once.
        if !seen_episodes.insert(episode_id.clone()) {
            continue;
        }
        let outcome = EpisodeOutcome::parse(&outcome).unwrap_or_default();
        let category = category_for(outcome, hint.as_deref());
        let entry = grouped.entry(category).or_insert_with(|| Evidence {
            sessions: BTreeSet::new(),
            episodes: Vec::new(),
        });
        entry.sessions.insert(session_id);
        entry.episodes.push(episode_id);
    }

    let mut written = 0usize;
    for (category, evidence) in grouped {
        let (key, trigger, strategy) = catalog(category);
        let evidence_count = evidence.sessions.len().max(0) as u32;
        if evidence_count == 0 {
            continue;
        }
        let existing = get_lesson(conn, &scope, category, key)?;
        let merged_count = existing
            .as_ref()
            .map(|lesson| lesson.evidence_count)
            .unwrap_or(0)
            .max(evidence_count);
        let mut source_ids = existing
            .as_ref()
            .map(|lesson| lesson.source_episode_ids.clone())
            .unwrap_or_default();
        for id in evidence.episodes {
            if !source_ids.contains(&id) {
                source_ids.push(id);
            }
        }
        if source_ids.len() > MAX_LESSON_SOURCE_EPISODES {
            let overflow = source_ids.len() - MAX_LESSON_SOURCE_EPISODES;
            source_ids.drain(0..overflow);
        }
        let lesson = EvoLesson {
            id: lesson_id(&scope, category, key),
            scope: scope.clone(),
            category,
            key: key.to_string(),
            trigger: trigger.to_string(),
            strategy: strategy.to_string(),
            confidence: confidence_for(merged_count),
            evidence_count: merged_count,
            project_count: existing
                .as_ref()
                .map(|l| l.project_count)
                .unwrap_or(1)
                .max(1),
            status: status_for(merged_count).to_string(),
            source_episode_ids: source_ids,
            created_at_ms: existing.as_ref().map(|l| l.created_at_ms).unwrap_or(now),
            updated_at_ms: now,
        };
        if upsert_lesson(conn, &lesson)? {
            written += 1;
        }
    }
    Ok(written)
}

/// Promote lessons seen in at least [`LESSON_GLOBAL_PROJECTS`] independent
/// project scopes to the global scope. Global copies intentionally keep no
/// source episode ids so project provenance cannot leak across projects.
pub fn promote_cross_project(conn: &Connection, now: i64) -> Result<usize, String> {
    // Sharing is opt-in. Without consent, lessons stay in their project.
    if !store::cross_project_sharing(conn)? {
        return Ok(0);
    }
    let mut stmt = conn
        .prepare(
            "SELECT scope, category, lesson_key, evidence_count, confidence
             FROM haru_evo_lessons
             WHERE scope <> 'global' AND scope NOT LIKE 'model:%' AND status IN ('supported','validated')
             ORDER BY updated_at_ms DESC
             LIMIT 2000",
        )
        .map_err(|e| format!("evo promote query: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, f64>(4)?,
            ))
        })
        .map_err(|e| format!("evo promote rows: {e}"))?;

    struct Group {
        projects: BTreeSet<String>,
        evidence: u32,
        confidence: f64,
    }
    let mut groups: BTreeMap<(String, String), Group> = BTreeMap::new();
    for row in rows {
        let (scope, category, key, evidence, confidence) =
            row.map_err(|e| format!("evo promote row: {e}"))?;
        let project = store::project_scope_of(&scope);
        if project == "global" {
            continue;
        }
        let group = groups.entry((category, key)).or_insert_with(|| Group {
            projects: BTreeSet::new(),
            evidence: 0,
            confidence: 0.0,
        });
        if group.projects.insert(project) {
            group.evidence = group.evidence.saturating_add(evidence.max(1) as u32);
        }
        group.confidence = group.confidence.max(confidence);
    }

    let mut promoted = 0usize;
    for ((category, key), group) in groups {
        let project_count = group.projects.len() as u32;
        if project_count < LESSON_GLOBAL_PROJECTS {
            continue;
        }
        let Some(category) = FailureCategory::parse(&category) else {
            continue;
        };
        let (_, trigger, strategy) = catalog(category);
        let existing = get_lesson(conn, "global", category, &key)?;
        let evidence_count = existing
            .as_ref()
            .map(|lesson| lesson.evidence_count)
            .unwrap_or(0)
            .max(group.evidence);
        let project_count = existing
            .as_ref()
            .map(|lesson| lesson.project_count)
            .unwrap_or(0)
            .max(project_count);
        let lesson = EvoLesson {
            id: lesson_id("global", category, &key),
            scope: "global".to_string(),
            category,
            key,
            trigger: trigger.to_string(),
            strategy: strategy.to_string(),
            confidence: confidence_for(evidence_count).max(group.confidence),
            evidence_count,
            project_count,
            status: status_for(evidence_count).to_string(),
            source_episode_ids: Vec::new(),
            created_at_ms: existing.as_ref().map(|l| l.created_at_ms).unwrap_or(now),
            updated_at_ms: now,
        };
        if upsert_lesson(conn, &lesson)? {
            promoted += 1;
        }
    }
    promoted += promote_model_lessons(conn, now)?;
    Ok(promoted)
}

/// Promote failures observed in at least two independent projects under the
/// same model into a model-scoped lesson. Model identity comes from the
/// independent evidence row, never from the agent's own claim, and the
/// resulting lesson keeps no source episode ids.
fn promote_model_lessons(conn: &Connection, now: i64) -> Result<usize, String> {
    let mut stmt = conn
        .prepare(
            "SELECT o.model, e.session_id, e.outcome, o.category, s.scope
             FROM haru_evo_outcomes o
             JOIN haru_evo_episodes e ON e.id = o.episode_id
             JOIN haru_evo_strategies s ON s.id = e.strategy_id
             WHERE o.model <> ''
               AND e.outcome IN ('false_completion','verification_failed','regression','user_corrected')
             ORDER BY o.created_at_ms DESC
             LIMIT 5000",
        )
        .map_err(|e| format!("evo model lesson query: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| format!("evo model lesson rows: {e}"))?;

    struct Group {
        sessions: BTreeSet<String>,
        projects: BTreeSet<String>,
    }
    let mut groups: BTreeMap<(String, FailureCategory), Group> = BTreeMap::new();
    for row in rows {
        let (model, session, outcome, hint, project) =
            row.map_err(|e| format!("evo model lesson row: {e}"))?;
        let project = store::project_scope_of(&project);
        if project == "global" {
            continue;
        }
        let outcome = EpisodeOutcome::parse(&outcome).unwrap_or_default();
        let category = category_for(outcome, hint.as_deref());
        let group = groups.entry((model, category)).or_insert_with(|| Group {
            sessions: BTreeSet::new(),
            projects: BTreeSet::new(),
        });
        group.sessions.insert(session);
        group.projects.insert(project);
    }

    let mut promoted = 0usize;
    for ((model, category), group) in groups {
        let project_count = group.projects.len() as u32;
        if project_count < LESSON_GLOBAL_PROJECTS {
            continue;
        }
        let Some(scope) = model_scope(&model) else {
            continue;
        };
        let (key, trigger, strategy) = catalog(category);
        let existing = get_lesson(conn, &scope, category, key)?;
        let evidence_count = existing
            .as_ref()
            .map(|lesson| lesson.evidence_count)
            .unwrap_or(0)
            .max(group.sessions.len() as u32);
        let project_count = existing
            .as_ref()
            .map(|lesson| lesson.project_count)
            .unwrap_or(0)
            .max(project_count);
        let lesson = EvoLesson {
            id: lesson_id(&scope, category, key),
            scope,
            category,
            key: key.to_string(),
            trigger: trigger.to_string(),
            strategy: strategy.to_string(),
            confidence: confidence_for(evidence_count),
            evidence_count,
            project_count,
            status: status_for(evidence_count).to_string(),
            source_episode_ids: Vec::new(),
            created_at_ms: existing.as_ref().map(|l| l.created_at_ms).unwrap_or(now),
            updated_at_ms: now,
        };
        if upsert_lesson(conn, &lesson)? {
            promoted += 1;
        }
    }
    Ok(promoted)
}

/// Lessons that may shape guidance for a scope: its own bot scope, its
/// project scope, the model scope (when known) and the global scope.
/// Provisional lessons are never injected.
pub fn guidance_lessons(
    conn: &Connection,
    scope: &str,
    limit: usize,
) -> Result<Vec<EvoLesson>, String> {
    guidance_lessons_with_model(conn, scope, None, limit)
}

pub fn guidance_lessons_with_model(
    conn: &Connection,
    scope: &str,
    model: Option<&str>,
    limit: usize,
) -> Result<Vec<EvoLesson>, String> {
    let scope = store::normalize_scope(scope);
    let project = store::project_scope_of(&scope);
    let mut scopes: Vec<String> = Vec::new();
    if scope != project {
        scopes.push(scope.clone());
    }
    scopes.push(project);
    // Model and global lessons are cross-project knowledge: only with consent.
    if store::cross_project_sharing(conn)? {
        if let Some(scope_key) = model.and_then(model_scope) {
            scopes.push(scope_key);
        }
        if !scopes.iter().any(|s| s == "global") {
            scopes.push("global".to_string());
        }
    }

    let mut out: Vec<EvoLesson> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for candidate_scope in scopes {
        let mut stmt = conn
            .prepare(
                "SELECT id, scope, category, lesson_key, trigger_text, strategy_text, confidence,
                        evidence_count, project_count, status, source_episode_ids_json,
                        created_at_ms, updated_at_ms
                 FROM haru_evo_lessons
                 WHERE scope = ?1 AND status IN ('supported','validated')
                 ORDER BY CASE status WHEN 'validated' THEN 0 ELSE 1 END, confidence DESC,
                          category ASC, lesson_key ASC
                 LIMIT ?2",
            )
            .map_err(|e| format!("evo guidance query: {e}"))?;
        let rows = stmt
            .query_map(params![candidate_scope, limit as i64], map_lesson)
            .map_err(|e| format!("evo guidance rows: {e}"))?;
        for row in rows {
            let lesson = row.map_err(|e| format!("evo guidance row: {e}"))?;
            if seen.insert((lesson.category.as_str().to_string(), lesson.key.clone())) {
                out.push(lesson);
            }
        }
        if out.len() >= limit {
            break;
        }
    }
    out.sort_by(|a, b| {
        let rank = |l: &EvoLesson| usize::from(l.status != "validated");
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.confidence.total_cmp(&a.confidence))
            .then_with(|| a.category.as_str().cmp(b.category.as_str()))
    });
    out.truncate(limit);
    Ok(out)
}

pub fn list_lessons(conn: &Connection, scope: &str) -> Result<Vec<EvoLesson>, String> {
    let scope = store::normalize_scope(scope);
    let project = store::project_scope_of(&scope);
    let mut stmt = conn
        .prepare(
            "SELECT id, scope, category, lesson_key, trigger_text, strategy_text, confidence,
                    evidence_count, project_count, status, source_episode_ids_json,
                    created_at_ms, updated_at_ms
             FROM haru_evo_lessons
             WHERE (scope IN (?1, ?2, 'global') OR scope LIKE ?3)
             ORDER BY scope ASC, confidence DESC, category ASC",
        )
        .map_err(|e| format!("evo lessons query: {e}"))?;
    let rows = stmt
        .query_map(
            params![scope, project, format!("{MODEL_SCOPE_PREFIX}%")],
            map_lesson,
        )
        .map_err(|e| format!("evo lessons rows: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("evo lessons row: {e}"))?);
    }
    Ok(out)
}

fn get_lesson(
    conn: &Connection,
    scope: &str,
    category: FailureCategory,
    key: &str,
) -> Result<Option<EvoLesson>, String> {
    conn.query_row(
        "SELECT id, scope, category, lesson_key, trigger_text, strategy_text, confidence,
                evidence_count, project_count, status, source_episode_ids_json,
                created_at_ms, updated_at_ms
         FROM haru_evo_lessons WHERE scope = ?1 AND category = ?2 AND lesson_key = ?3",
        params![scope, category.as_str(), key],
        map_lesson,
    )
    .optional()
    .map_err(|e| format!("evo lesson lookup: {e}"))
}

fn map_lesson(row: &rusqlite::Row<'_>) -> rusqlite::Result<EvoLesson> {
    let category: String = row.get(2)?;
    let source_json: String = row.get(10)?;
    Ok(EvoLesson {
        id: row.get(0)?,
        scope: row.get(1)?,
        category: FailureCategory::parse(&category).unwrap_or_default(),
        key: row.get(3)?,
        trigger: row.get(4)?,
        strategy: row.get(5)?,
        confidence: row.get(6)?,
        evidence_count: row.get::<_, i64>(7)?.max(0) as u32,
        project_count: row.get::<_, i64>(8)?.max(0) as u32,
        status: row.get(9)?,
        source_episode_ids: parse_source_ids(&source_json),
        created_at_ms: row.get(11)?,
        updated_at_ms: row.get(12)?,
    })
}

/// Insert or update a lesson and enforce the per-scope cap. Returns whether a
/// row was written.
pub fn upsert_lesson(conn: &Connection, lesson: &EvoLesson) -> Result<bool, String> {
    conn.execute(
        "INSERT INTO haru_evo_lessons
            (id, scope, category, lesson_key, trigger_text, strategy_text, confidence,
             evidence_count, project_count, status, source_episode_ids_json,
             created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(scope, category, lesson_key) DO UPDATE SET
            trigger_text = excluded.trigger_text,
            strategy_text = excluded.strategy_text,
            confidence = excluded.confidence,
            evidence_count = excluded.evidence_count,
            project_count = excluded.project_count,
            status = excluded.status,
            source_episode_ids_json = excluded.source_episode_ids_json,
            updated_at_ms = excluded.updated_at_ms",
        params![
            lesson.id,
            lesson.scope,
            lesson.category.as_str(),
            lesson.key,
            lesson.trigger,
            lesson.strategy,
            lesson.confidence,
            i64::from(lesson.evidence_count),
            i64::from(lesson.project_count),
            lesson.status,
            source_ids_json(&lesson.source_episode_ids),
            lesson.created_at_ms,
            lesson.updated_at_ms,
        ],
    )
    .map_err(|e| format!("evo lesson upsert: {e}"))?;

    // Keep the newest rows when a scope exceeds its cap.
    conn.execute(
        "DELETE FROM haru_evo_lessons WHERE scope = ?1 AND id NOT IN (
            SELECT id FROM haru_evo_lessons WHERE scope = ?1
            ORDER BY updated_at_ms DESC LIMIT ?2)",
        params![lesson.scope, MAX_LESSONS_PER_SCOPE],
    )
    .map_err(|e| format!("evo lesson prune: {e}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [FailureCategory; 12] = [
        FailureCategory::BoundaryCondition,
        FailureCategory::RequirementOmission,
        FailureCategory::Concurrency,
        FailureCategory::StateManagement,
        FailureCategory::Verification,
        FailureCategory::PrematureCompletion,
        FailureCategory::ToolMisuse,
        FailureCategory::Efficiency,
        FailureCategory::Recovery,
        FailureCategory::ContextLoss,
        FailureCategory::Planning,
        FailureCategory::Unknown,
    ];

    #[test]
    fn every_category_has_one_bounded_private_catalog_entry() {
        let mut keys = BTreeSet::new();
        for category in ALL {
            let (key, trigger, strategy) = catalog(category);
            assert!(keys.insert(key), "duplicate lesson key {key}");
            assert!(!trigger.is_empty() && !strategy.is_empty());
            for text in [trigger, strategy] {
                assert!(!text.contains("\\"));
                assert!(!text.contains(":/"));
                assert!(!text.contains("C:"));
            }
        }
    }

    #[test]
    fn confidence_and_status_are_monotonic() {
        let mut previous = -1.0;
        for evidence in 0..10 {
            let confidence = confidence_for(evidence);
            assert!(confidence > previous);
            assert!(confidence < 1.0);
            previous = confidence;
        }
        assert_eq!(status_for(0), "provisional");
        assert_eq!(status_for(1), "provisional");
        assert_eq!(status_for(2), "supported");
        assert_eq!(status_for(3), "validated");
        assert_eq!(status_for(100), "validated");
    }

    #[test]
    fn guidance_lines_are_bounded() {
        let lesson = EvoLesson {
            id: "id".into(),
            scope: "global".into(),
            category: FailureCategory::Concurrency,
            key: "k".into(),
            trigger: "t".into(),
            strategy: "x".repeat(5000),
            confidence: 0.9,
            evidence_count: 5,
            project_count: 3,
            status: "validated".into(),
            source_episode_ids: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        assert_eq!(
            lesson.guidance_line().chars().count(),
            MAX_LESSON_GUIDANCE_CHARS
        );
        assert!(lesson.is_shareable());
    }
}
