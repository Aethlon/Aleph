//! EVO skill registry: mine bounded, evidence-backed skills from validated
//! episodes, list them per scope/bot, and share them across Crew scopes.
//!
//! Skills never store raw episode text, goals, or evidence payloads — only
//! curated instructions plus episode ids and a smoothed confidence. This keeps
//! secrets or incidental transcript content out of the skill registry.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::store;
use super::{is_validated_episode, EvoEpisode, EvoStrategy};

/// Hard cap on persisted skills per scope (project scope or bot scope).
pub const MAX_SKILLS_PER_SCOPE: usize = 64;
/// Bound on source episode ids retained per skill.
pub const MAX_SKILL_SOURCE_EPISODES: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvoSkill {
    pub id: String,
    pub scope: String,
    pub bot_id: Option<String>,
    pub name: String,
    pub description: String,
    pub content: String,
    pub source_episode_ids: Vec<String>,
    pub confidence: f64,
    pub validated: bool,
    pub generation: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub shared: bool,
}

struct SkillPattern {
    name: &'static str,
    description: &'static str,
    content: &'static str,
}

const SKILL_PATTERNS: &[SkillPattern] = &[
    SkillPattern {
        name: "verify-before-finish",
        description: "Verify changes with concrete evidence before declaring done.",
        content: "Run the relevant build, tests, or checks for each change and cite the observed result before declaring the task complete. If a check fails, repair it and re-run rather than reporting success early.",
    },
    SkillPattern {
        name: "investigate-before-edit",
        description: "Ground edits in observed code and repository context first.",
        content: "Search and read the relevant files, symbols, and behavior before editing. Prefer targeted reads and observed behavior over guessing.",
    },
    SkillPattern {
        name: "batch-read",
        description: "Batch related reads and steps to reduce tool pressure.",
        content: "Group related file reads and searches into fewer, focused calls, and avoid repeated broad scans while narrowing the edit surface.",
    },
    SkillPattern {
        name: "repair-failing-check",
        description: "Repair failing checks with a bounded investigation and re-verification cycle.",
        content: "When a check fails, inspect the failure, identify the root cause, make a small targeted fix, and re-run the check before settling. Do not claim success while a known check is failing.",
    },
];

fn lower(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn contains_any(value: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| value.contains(needle))
}

fn pattern_matches(pattern: &str, episode: &EvoEpisode) -> bool {
    if !is_validated_episode(episode) {
        return false;
    }
    let context = lower(&episode.context);
    let goal = lower(&episode.goal);
    let evidence = lower(&episode.evidence);
    let repair_shape = contains_any(
        &context,
        &[
            "repair",
            "fix",
            "bug",
            "error",
            "fail",
            "investigate",
            "research",
        ],
    ) || contains_any(&goal, &["repair", "fix", "bug", "error", "fail"]);
    let refactor_shape = contains_any(&context, &["refactor", "cleanup", "rename", "move"]);
    match pattern {
        "verify-before-finish" => !episode.evidence.trim().is_empty(),
        "investigate-before-edit" => {
            repair_shape || refactor_shape || episode.had_error || episode.files_changed >= 3
        }
        "batch-read" => {
            episode.tool_calls >= 4
                || episode.files_changed >= 2
                || refactor_shape
                || contains_any(&context, &["feature", "implement", "add", "build"])
        }
        "repair-failing-check" => {
            episode.had_error
                || contains_any(&context, &["repair", "fix", "bug", "error", "fail"])
                || contains_any(&evidence, &["repair", "fixed", "failure"])
        }
        _ => false,
    }
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

/// Pure pattern mining: turn validated episodes into bounded, evidence-backed
/// skill drafts. Only patterns with at least one matching validated episode
/// with non-empty evidence are returned.
pub fn mine_skill_drafts(
    scope: &str,
    bot_id: Option<&str>,
    episodes: &[EvoEpisode],
    active: &EvoStrategy,
    now: i64,
) -> Vec<EvoSkill> {
    let validated: Vec<&EvoEpisode> = episodes
        .iter()
        .filter(|episode| is_validated_episode(episode))
        .collect();
    if validated.is_empty() {
        return Vec::new();
    }
    let total = validated.len() as f64;
    let mut drafts: Vec<EvoSkill> = Vec::new();
    for pattern in SKILL_PATTERNS {
        let mut source_ids: Vec<String> = Vec::new();
        for episode in &validated {
            if pattern_matches(pattern.name, episode) && !source_ids.contains(&episode.id) {
                source_ids.push(episode.id.clone());
            }
        }
        if source_ids.is_empty() {
            continue;
        }
        let matched = source_ids.len();
        source_ids.truncate(MAX_SKILL_SOURCE_EPISODES);
        let confidence = round6(((matched as f64 + 1.0) / (total + 2.0)).clamp(0.0, 1.0));
        drafts.push(EvoSkill {
            id: uuid::Uuid::new_v4().to_string(),
            scope: scope.to_string(),
            bot_id: bot_id.map(str::to_string),
            name: pattern.name.to_string(),
            description: pattern.description.to_string(),
            content: pattern.content.to_string(),
            source_episode_ids: source_ids,
            confidence,
            validated: true,
            generation: active.generation.max(1),
            created_at_ms: now,
            updated_at_ms: now,
            shared: false,
        });
    }
    drafts
}

/// Mine and persist skills for one scope during `evolve`. Existing skills are
/// updated (merging episode ids) rather than duplicated; the per-scope cap is
/// enforced by `store::upsert_skill`.
pub fn mine_skills_for_scope(
    conn: &Connection,
    scope: &str,
    episodes: &[EvoEpisode],
    active: &EvoStrategy,
    now: i64,
) -> Result<Vec<EvoSkill>, String> {
    let scope = store::normalize_scope(scope);
    let bot_id = store::bot_id_from_scope(&scope);
    let drafts = mine_skill_drafts(&scope, bot_id.as_deref(), episodes, active, now);
    let mut out = Vec::with_capacity(drafts.len());
    for mut draft in drafts {
        if let Some(existing) = store::get_skill_by_scope_and_name(conn, &scope, &draft.name)? {
            let mut merged = existing.source_episode_ids.clone();
            for id in &draft.source_episode_ids {
                if !merged.iter().any(|existing_id| existing_id == id) {
                    merged.push(id.clone());
                }
            }
            if merged.len() > MAX_SKILL_SOURCE_EPISODES {
                let overflow = merged.len() - MAX_SKILL_SOURCE_EPISODES;
                merged.drain(0..overflow);
            }
            draft.source_episode_ids = merged;
            draft.id = existing.id;
            draft.created_at_ms = existing.created_at_ms;
            draft.shared = existing.shared;
        }
        if let Some(stored) = store::upsert_skill(conn, &draft, now)? {
            out.push(stored);
        }
    }
    Ok(out)
}

pub fn list_skills_conn(
    conn: &Connection,
    dir: &str,
    bot_id: Option<&str>,
) -> Result<Vec<EvoSkill>, String> {
    let scope = store::strategy_scope_key(dir, bot_id);
    store::ensure_schema(conn)?;
    store::list_skills_for_scope(conn, &scope)
}

pub fn list_skills(dir: &str, bot_id: Option<&str>) -> Result<Vec<EvoSkill>, String> {
    let conn = super::open_connection()?;
    list_skills_conn(&conn, dir, bot_id)
}

/// Mine skills for the project scope from its recorded episodes.
pub fn mine_skills(dir: &str) -> Result<Vec<EvoSkill>, String> {
    let scope = store::normalize_scope(dir);
    let mut conn = super::open_connection()?;
    store::ensure_schema(&conn)?;
    let now = store::now_ms();
    store::ensure_scope_seeded(&mut conn, &scope, now)?;
    let active = store::get_active_strategy(&mut conn, &scope)?;
    let mut episodes = store::list_episodes_for_scope(&conn, &scope, super::MAX_EPISODES_LOADED)?;
    episodes.reverse();
    mine_skills_for_scope(&conn, &scope, &episodes, &active, now)?;
    store::list_skills_for_scope(&conn, &scope)
}

fn skill_in_project(project_scope: &str, skill_scope: &str) -> bool {
    if skill_scope == project_scope {
        return true;
    }
    let prefix = format!("{project_scope}{}", store::SCOPE_BOT_SEPARATOR);
    skill_scope.starts_with(&prefix)
}

/// Share a skill. With no targets, mark it `shared` in place. With target bot
/// ids, also copy it into each target bot scope (or the project scope for
/// `"*"` / `"project"`), preserving provenance and confidence.
pub fn share_skill_conn(
    conn: &Connection,
    dir: &str,
    skill_id: &str,
    target_bot_ids: Option<Vec<String>>,
) -> Result<EvoSkill, String> {
    let project_scope = store::normalize_scope(dir);
    let skill_id = skill_id.trim();
    if skill_id.is_empty() {
        return Err("EVO skill id is required".to_string());
    }
    store::ensure_schema(conn)?;
    let now = store::now_ms();
    let source = store::get_skill_by_id(conn, skill_id)?
        .filter(|skill| skill_in_project(&project_scope, &skill.scope))
        .ok_or_else(|| format!("EVO skill not found in scope: {skill_id}"))?;

    if let Some(targets) = target_bot_ids {
        for raw_target in targets {
            let target = raw_target.trim();
            if target.is_empty() {
                continue;
            }
            let (target_scope, target_bot_id) = if target == "*"
                || target.eq_ignore_ascii_case("project")
                || target.eq_ignore_ascii_case("global")
            {
                (project_scope.clone(), None)
            } else {
                (
                    store::strategy_scope_key(&project_scope, Some(target)),
                    Some(target.to_string()),
                )
            };
            if target_scope == source.scope {
                continue;
            }
            let copy = EvoSkill {
                id: uuid::Uuid::new_v4().to_string(),
                scope: target_scope,
                bot_id: target_bot_id,
                name: source.name.clone(),
                description: source.description.clone(),
                content: source.content.clone(),
                source_episode_ids: source.source_episode_ids.clone(),
                confidence: source.confidence,
                validated: source.validated,
                generation: source.generation,
                created_at_ms: now,
                updated_at_ms: now,
                shared: true,
            };
            store::upsert_skill(conn, &copy, now)?;
        }
    }
    store::set_skill_shared(conn, &source.id, now)?;
    store::get_skill_by_id(conn, &source.id)?
        .ok_or_else(|| format!("EVO skill disappeared after share: {skill_id}"))
}

pub fn share_skill(
    dir: &str,
    skill_id: &str,
    target_bot_ids: Option<Vec<String>>,
) -> Result<EvoSkill, String> {
    let conn = super::open_connection()?;
    share_skill_conn(&conn, dir, skill_id, target_bot_ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::evo::engine::builtin_genome;
    use crate::agent::evo::outcome::EpisodeOutcome;
    use crate::agent::evo::{EvoTurnSignal, MIN_VALIDATED_EPISODES};

    fn episode(
        id: &str,
        context: &str,
        evidence: &str,
        had_error: bool,
        tool_calls: u32,
        files_changed: usize,
        validated: bool,
    ) -> EvoEpisode {
        EvoEpisode {
            id: id.to_string(),
            thread_id: None,
            session_id: format!("session-{id}"),
            strategy_id: "strat".to_string(),
            goal: "goal".to_string(),
            context: context.to_string(),
            success: validated,
            verified: validated,
            validated,
            files_changed,
            tool_calls,
            had_error,
            duration_ms: 1000,
            evidence: evidence.to_string(),
            created_at_ms: 1,
            outcome: if validated {
                EpisodeOutcome::VerifiedSuccess
            } else {
                EpisodeOutcome::Unverified
            },
        }
    }

    fn active_strategy() -> EvoStrategy {
        EvoStrategy {
            id: "strat".to_string(),
            name: "careful-repair".to_string(),
            description: "test".to_string(),
            guidance: "test".to_string(),
            verify_before_done: true,
            investigate_first: true,
            max_continuation_nudges: 4,
            generation: 3,
            bot_id: None,
            genome: builtin_genome("careful-repair"),
            lessons: Vec::new(),
            source: "test".to_string(),
            scope: "scope".to_string(),
            status: "active".to_string(),
            version: 1,
            score: 0.5,
            trials: 0,
            wins: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn mining_requires_validated_evidence_and_produces_bounded_curated_skills() {
        let episodes = vec![
            episode(
                "v1",
                "fix bug in parser",
                "cargo test passed",
                true,
                9,
                3,
                true,
            ),
            episode(
                "v2",
                "implement feature",
                "cargo test passed",
                false,
                5,
                2,
                true,
            ),
            episode("f1", "fix bug", "", false, 1, 1, false),
        ];
        let drafts = mine_skill_drafts("scope", None, &episodes, &active_strategy(), 100);
        let names: Vec<&str> = drafts.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"verify-before-finish"));
        assert!(names.contains(&"investigate-before-edit"));
        assert!(names.contains(&"batch-read"));
        assert!(names.contains(&"repair-failing-check"));
        for draft in &drafts {
            assert!(draft.validated);
            assert!(!draft.source_episode_ids.is_empty());
            assert!(draft
                .source_episode_ids
                .iter()
                .all(|id| id == "v1" || id == "v2"));
            assert!(draft.confidence > 0.0 && draft.confidence <= 1.0);
            assert_eq!(draft.generation, 3);
            // Curated content never embeds raw evidence or secret-like text.
            assert!(!draft.content.contains("cargo test passed"));
            assert!(!draft.description.contains("parser"));
        }

        // Only failed episodes -> no evidence-backed skills.
        let failed = vec![episode("f1", "fix bug", "", false, 1, 1, false)];
        assert!(mine_skill_drafts("scope", None, &failed, &active_strategy(), 100).is_empty());
    }

    #[test]
    fn skill_cap_is_enforced_per_scope() {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        store::ensure_schema(&conn).expect("schema");
        let scope = "C:/work/skill-cap";
        for idx in 0..(MAX_SKILLS_PER_SCOPE + 12) {
            let skill = EvoSkill {
                id: uuid::Uuid::new_v4().to_string(),
                scope: scope.to_string(),
                bot_id: None,
                name: format!("skill-{idx}"),
                description: "d".to_string(),
                content: "c".to_string(),
                source_episode_ids: vec!["ep".to_string()],
                confidence: 0.5 + (idx as f64) * 0.001,
                validated: true,
                generation: 1,
                created_at_ms: idx as i64,
                updated_at_ms: idx as i64,
                shared: false,
            };
            store::upsert_skill(&conn, &skill, idx as i64).expect("upsert skill");
        }
        let skills = store::list_skills_for_scope(&conn, scope).expect("list");
        assert_eq!(skills.len(), MAX_SKILLS_PER_SCOPE);
        assert!(skills.iter().all(|skill| skill.name != "skill-0"));
    }

    #[test]
    fn share_marks_shared_and_copies_to_target_bot_scopes() {
        let mut conn = Connection::open_in_memory().expect("in-memory sqlite");
        store::ensure_schema(&conn).expect("schema");
        let dir = "C:/work/skill-share";
        let project_scope = store::normalize_scope(dir);
        let now = store::now_ms();
        store::ensure_scope_seeded(&mut conn, &project_scope, now).expect("seed");
        let skill = EvoSkill {
            id: "skill-1".to_string(),
            scope: project_scope.clone(),
            bot_id: None,
            name: "verify-before-finish".to_string(),
            description: "verify".to_string(),
            content: "run checks".to_string(),
            source_episode_ids: vec!["ep1".to_string()],
            confidence: 0.8,
            validated: true,
            generation: 1,
            created_at_ms: now,
            updated_at_ms: now,
            shared: false,
        };
        store::upsert_skill(&conn, &skill, now).expect("insert skill");

        let shared = share_skill_conn(&conn, dir, "skill-1", Some(vec!["bot-a".to_string()]))
            .expect("share skill");
        assert!(shared.shared);
        let bot_skills = list_skills_conn(&conn, dir, Some("bot-a")).expect("bot skills");
        assert_eq!(bot_skills.len(), 1);
        assert_eq!(bot_skills[0].name, "verify-before-finish");
        assert!(bot_skills[0].shared);
        assert_eq!(bot_skills[0].bot_id.as_deref(), Some("bot-a"));
        assert_eq!(bot_skills[0].source_episode_ids, vec!["ep1".to_string()]);

        let marked_only = share_skill_conn(&conn, dir, "skill-1", None).expect("mark shared");
        assert!(marked_only.shared);
        // Skills from another project are not shareable through this scope.
        let other = EvoSkill {
            id: "other-skill".to_string(),
            scope: store::normalize_scope("C:/work/other-project"),
            bot_id: None,
            name: "other".to_string(),
            description: "d".to_string(),
            content: "c".to_string(),
            source_episode_ids: vec![],
            confidence: 0.5,
            validated: true,
            generation: 1,
            created_at_ms: now,
            updated_at_ms: now,
            shared: false,
        };
        store::upsert_skill(&conn, &other, now).expect("insert other");
        assert!(share_skill_conn(&conn, dir, "other-skill", None).is_err());
    }

    #[test]
    fn mining_constants_stay_consistent() {
        assert!(MIN_VALIDATED_EPISODES >= 2);
        let signal = EvoTurnSignal {
            success: true,
            verified: true,
            ..Default::default()
        };
        assert!(signal.success && signal.verified);
    }
}
