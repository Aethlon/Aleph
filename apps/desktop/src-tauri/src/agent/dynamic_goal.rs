//! Durable, revisioned dynamic goal layer for Aleph Code ARK.
//!
//! The thread goal (`goals.rs`) stays the user's durable baseline. This module
//! adds an additive, run-scoped-and-durable projection on top of it: corrective
//! steers adjust focus/constraints, superseding steers replace the direction,
//! and observed progress records bounded evidence. Every meaningful change is
//! persisted as a revision row so the UI and audit trail can read prior states
//! without ever rewriting the stored `ThreadGoal` row.

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use super::goals::ThreadGoal;

/// Maximum number of progress notes kept on the live goal.
pub const MAX_PROGRESS_NOTES: usize = 10;
/// Maximum number of correction constraints kept on the live goal.
pub const MAX_CONSTRAINTS: usize = 12;
const MAX_FOCUS_CHARS: usize = 240;
const MAX_PROGRESS_NOTE_CHARS: usize = 200;
const MAX_OBJECTIVE_CHARS: usize = 400;

const SUPERSEDED_FOCUS: &str = "Answer the latest steer...";
const CHANGE_APPROACH_FOCUS: &str = "Change approach — the current approach is not making progress";
const VERIFY_REPAIR_FOCUS: &str = "Repair the failed verification and re-run the focused check";

/// The live dynamic goal for one thread.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicGoal {
    pub thread_id: String,
    pub objective: String,
    pub definition_of_done: Vec<String>,
    pub constraints: Vec<String>,
    pub focus: Option<String>,
    pub progress: Vec<String>,
    pub superseded: bool,
    pub source: String,
    pub revision: i64,
    pub updated_at_ms: i64,
}

/// One durable revision snapshot of a dynamic goal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicGoalRevision {
    pub thread_id: String,
    pub revision: i64,
    pub objective: String,
    pub definition_of_done: Vec<String>,
    pub constraints: Vec<String>,
    pub focus: Option<String>,
    pub progress: Vec<String>,
    pub superseded: bool,
    pub source: String,
    pub reason: String,
    pub created_at_ms: i64,
}

/// Which dynamic goal governs a run that is starting, and whether the stored
/// row needs a new revision written for it.
#[derive(Debug, Clone)]
pub struct DynamicGoalRunStart {
    pub goal: DynamicGoal,
    /// Persistence reason when this run starts a new revision; `None` when the
    /// stored goal already matches the run and needs no write.
    pub persist_reason: Option<&'static str>,
}

/// Observed run evidence passed to [`DynamicGoal::observe_progress`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProgressObservation {
    pub files_changed: usize,
    pub verification_passed: Option<bool>,
    pub verification_detail: Option<String>,
    pub tool_successes: u32,
    pub tool_failures: u32,
    pub unproductive_streak: u32,
    pub ledger_accepted: usize,
    pub ledger_open: usize,
    pub stage: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MeaningfulState {
    objective: String,
    definition_of_done: Vec<String>,
    constraints: Vec<String>,
    focus: Option<String>,
    progress: Vec<String>,
    superseded: bool,
}

impl DynamicGoal {
    /// Build the run's initial dynamic goal from the durable thread goal (when
    /// present) and the opening prompt.
    pub fn from_goal(goal: Option<&ThreadGoal>, opening: &str) -> Self {
        let opening_clean = opening.trim();
        let (thread_id, objective, definition_of_done, constraints, source) = match goal {
            Some(goal) => {
                let goal_text = goal.goal.trim();
                let objective = if goal_text.is_empty() {
                    opening_clean.to_string()
                } else {
                    goal_text.to_string()
                };
                let source = if goal_text.is_empty() && !opening_clean.is_empty() {
                    "opening"
                } else {
                    "goal"
                };
                (
                    goal.thread_id.clone(),
                    objective,
                    clean_items(&goal.definition_of_done),
                    clean_items(&goal.constraints),
                    source.to_string(),
                )
            }
            None => (
                String::new(),
                opening_clean.to_string(),
                Vec::new(),
                Vec::new(),
                "opening".to_string(),
            ),
        };
        Self {
            thread_id,
            objective,
            definition_of_done,
            constraints,
            focus: None,
            progress: Vec::new(),
            superseded: false,
            source,
            revision: 0,
            updated_at_ms: chrono::Utc::now().timestamp_millis(),
        }
    }

    /// Decide which dynamic goal governs a run that is starting.
    ///
    /// The stored row is thread-scoped and durable, but a goal belongs to the
    /// run that produced it: a fresh prompt that is unrelated to the stored
    /// objective must not inherit that objective, its definition of done or
    /// its run-scoped pressure (focus, progress, supersession). Rules:
    ///
    /// - No stored goal: synthesize from the durable baseline / opening
    ///   prompt and persist a `run_start` revision.
    /// - Stored goal was superseded by a steer in an earlier run: keep the
    ///   direction the steer established, drop the retired goal's DoD and
    ///   constraints, and start the new run unsuperseded.
    /// - Opening prompt unrelated to the stored objective (or objective
    ///   empty): rebuild from the durable baseline / new opening prompt.
    /// - Opening prompt empty (resume / crash recovery): keep everything,
    ///   including run-scoped pressure.
    /// - Related opening prompt: keep objective/DoD/constraints but drop the
    ///   previous run's focus, progress and supersession.
    pub fn resume_for_run(
        loaded: Option<DynamicGoal>,
        baseline: Option<&ThreadGoal>,
        opening: &str,
        thread_id: &str,
    ) -> DynamicGoalRunStart {
        let opening_clean = opening.trim();
        let Some(mut goal) = loaded else {
            let mut fresh = DynamicGoal::from_goal(baseline, opening_clean);
            fresh.thread_id = thread_id.to_string();
            return DynamicGoalRunStart {
                goal: fresh,
                persist_reason: Some("run_start"),
            };
        };
        goal.thread_id = thread_id.to_string();
        if goal.superseded {
            // The steer replaced the objective; the old goal's DoD/constraints
            // were retired with it and must not come back on a new run.
            goal.definition_of_done.clear();
            goal.constraints.clear();
            goal.begin_run();
            return DynamicGoalRunStart {
                goal,
                persist_reason: Some("stale_goal_reset"),
            };
        }
        if goal.objective.trim().is_empty()
            || (!opening_clean.is_empty() && !goal.relates_to_opening(opening_clean))
        {
            let mut fresh = DynamicGoal::from_goal(baseline, opening_clean);
            fresh.thread_id = thread_id.to_string();
            return DynamicGoalRunStart {
                goal: fresh,
                persist_reason: Some("stale_goal_reset"),
            };
        }
        if opening_clean.is_empty() {
            return DynamicGoalRunStart {
                goal,
                persist_reason: None,
            };
        }
        let had_run_state = goal.focus.is_some() || !goal.progress.is_empty();
        if had_run_state {
            goal.begin_run();
            return DynamicGoalRunStart {
                goal,
                persist_reason: Some("run_start"),
            };
        }
        DynamicGoalRunStart {
            goal,
            persist_reason: None,
        }
    }

    /// Drop run-scoped pressure carried from a previous run. The objective,
    /// DoD and constraints stay; focus, progress and supersession belong to
    /// the run that produced them.
    pub fn begin_run(&mut self) {
        self.focus = None;
        self.progress.clear();
        self.superseded = false;
        self.updated_at_ms = chrono::Utc::now().timestamp_millis();
    }

    /// True when `opening` plausibly continues this goal's objective rather
    /// than starting an unrelated task. Short continuation prompts ("continue",
    /// "yes, do it") keep the goal; a prompt sharing meaningful tokens with
    /// the objective keeps it; anything else is treated as a new task.
    pub fn relates_to_opening(&self, opening: &str) -> bool {
        let objective = self.objective.trim();
        if objective.is_empty() {
            return false;
        }
        let opening_clean = opening.trim();
        if opening_clean.is_empty() {
            return true;
        }
        let opening_tokens = significant_tokens(opening_clean);
        // Continuation follow-ups carry no topic of their own; they refer to
        // the active objective ("continue", "yes go ahead", "looks good").
        if is_continuation_opening(opening_clean) {
            return true;
        }
        let objective_tokens = significant_tokens(objective);
        if objective_tokens.is_empty() || opening_tokens.is_empty() {
            return false;
        }
        let overlap = objective_tokens
            .iter()
            .filter(|token| opening_tokens.contains(token))
            .count();
        let smaller = objective_tokens.len().min(opening_tokens.len()).max(1);
        // At least 20% of the smaller side's meaningful tokens overlap.
        overlap * 5 >= smaller
    }

    fn meaningful_state(&self) -> MeaningfulState {
        MeaningfulState {
            objective: self.objective.clone(),
            definition_of_done: self.definition_of_done.clone(),
            constraints: self.constraints.clone(),
            focus: self.focus.clone(),
            progress: self.progress.clone(),
            superseded: self.superseded,
        }
    }

    fn same_meaningful_state(&self, other: &DynamicGoal) -> bool {
        self.meaningful_state() == other.meaningful_state()
    }

    /// Append a bounded, deduplicated progress note. Returns whether the list
    /// changed.
    fn push_progress(&mut self, note: String) -> bool {
        let note = summarize(&note, MAX_PROGRESS_NOTE_CHARS);
        if note.is_empty() || self.progress.iter().any(|seen| seen == &note) {
            return false;
        }
        self.progress.push(note);
        while self.progress.len() > MAX_PROGRESS_NOTES {
            self.progress.remove(0);
        }
        true
    }

    /// Apply a delivered user steer. Corrective steers update focus,
    /// constraints and progress; superseding steers replace the objective and
    /// mark the old goal retired. Returns whether anything meaningful changed.
    pub fn apply_steer(
        &mut self,
        steer: &str,
        corrective: bool,
        supersedes: bool,
        replacement: Option<&str>,
    ) -> bool {
        let trimmed = steer.trim();
        if trimmed.is_empty() {
            return false;
        }
        let before = self.meaningful_state();
        if supersedes {
            let direction = replacement
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(trimmed);
            self.objective = summarize(direction, MAX_OBJECTIVE_CHARS);
            self.superseded = true;
            self.focus = Some(SUPERSEDED_FOCUS.to_string());
            let summary = summarize(trimmed, MAX_PROGRESS_NOTE_CHARS.saturating_sub(40));
            let note = if summary.is_empty() {
                "Steer superseded the prior objective".to_string()
            } else {
                format!("Steer superseded the prior objective: {summary}")
            };
            self.push_progress(note);
        } else if corrective {
            let focus_summary = summarize(trimmed, MAX_FOCUS_CHARS.saturating_sub(24));
            self.focus = Some(if focus_summary.is_empty() {
                "Apply the latest user correction".to_string()
            } else {
                format!("Apply user correction: {focus_summary}")
            });
            let constraint = summarize(trimmed, MAX_PROGRESS_NOTE_CHARS);
            if !constraint.is_empty() && !self.constraints.iter().any(|seen| seen == &constraint) {
                self.constraints.push(constraint);
                while self.constraints.len() > MAX_CONSTRAINTS {
                    self.constraints.remove(0);
                }
            }
            let note_summary = summarize(trimmed, MAX_PROGRESS_NOTE_CHARS.saturating_sub(20));
            if !note_summary.is_empty() {
                self.push_progress(format!("User correction: {note_summary}"));
            }
        } else {
            return false;
        }
        let changed = before != self.meaningful_state();
        if changed {
            self.updated_at_ms = chrono::Utc::now().timestamp_millis();
        }
        changed
    }

    /// Record observed run progress. Updates are bounded and only touch state
    /// when evidence adds a new note or changes focus. Returns whether anything
    /// meaningful changed.
    pub fn observe_progress(&mut self, observation: &ProgressObservation) -> bool {
        let before = self.meaningful_state();
        let superseded = self.superseded;

        if observation.files_changed > 0 {
            self.push_progress(format!("Files changed: {}", observation.files_changed));
        }

        if let Some(passed) = observation.verification_passed {
            let detail = observation
                .verification_detail
                .as_deref()
                .map(|value| summarize(value, 140))
                .filter(|value| !value.is_empty());
            if passed {
                let note = match detail {
                    Some(detail) => format!("Verification passed: {detail}"),
                    None => "Verification passed".to_string(),
                };
                self.push_progress(note);
                if !superseded
                    && self.focus.as_deref().is_some_and(|focus| {
                        focus.starts_with("Repair the failed verification")
                            || focus.starts_with("Change approach")
                    })
                {
                    self.focus = None;
                }
            } else {
                let note = match detail {
                    Some(detail) => format!("Verification failed: {detail}"),
                    None => "Verification failed".to_string(),
                };
                self.push_progress(note);
                if !superseded {
                    self.focus = Some(VERIFY_REPAIR_FOCUS.to_string());
                }
            }
        }

        if observation.ledger_accepted > 0 {
            let note = if observation.ledger_open > 0 {
                format!(
                    "Ledger accepted {}/{} criteria",
                    observation.ledger_accepted,
                    observation.ledger_accepted + observation.ledger_open
                )
            } else {
                format!(
                    "Ledger accepted all {} criteria",
                    observation.ledger_accepted
                )
            };
            self.push_progress(note);
        }

        let stage = summarize(&observation.stage, 60);
        if !stage.is_empty() {
            self.push_progress(format!("Stage: {stage}"));
        }

        let repeated_failures = observation.unproductive_streak >= 2
            || (observation.tool_failures >= 3 && observation.tool_successes == 0)
            || (observation.tool_failures >= 2
                && observation.tool_successes == 0
                && observation.unproductive_streak >= 1);
        if repeated_failures {
            self.push_progress(format!(
                "Repeated failures: {} tool failure(s), unproductive streak {}",
                observation.tool_failures, observation.unproductive_streak
            ));
            if !superseded {
                self.focus = Some(CHANGE_APPROACH_FOCUS.to_string());
            }
        }

        let changed = before != self.meaningful_state();
        if changed {
            self.updated_at_ms = chrono::Utc::now().timestamp_millis();
        }
        changed
    }

    /// Convert the live dynamic goal to the `ThreadGoal` shape consumed by the
    /// deterministic goal gate and execution ledger. The durable row is never
    /// written from this conversion.
    pub fn to_thread_goal(&self) -> ThreadGoal {
        ThreadGoal {
            thread_id: self.thread_id.clone(),
            goal: self.objective.clone(),
            definition_of_done: self.definition_of_done.clone(),
            constraints: self.constraints.clone(),
            side_notes: Vec::new(),
            updated_at_ms: self.updated_at_ms,
        }
    }

    /// Render the live goal as the bounded `Current objective` section. Includes
    /// focus and recent progress compactly; a superseded goal suppresses the old
    /// definition of done and constraints.
    pub fn render_objective(&self) -> String {
        self.render_objective_with_phase("dynamic goal", None)
    }

    /// [`Self::render_objective`] with an explicit phase hint and optional
    /// run-scoped requirement notes. The result stays within
    /// [`super::goals::CURRENT_OBJECTIVE_MAX_CHARS`].
    pub fn render_objective_with_phase(
        &self,
        phase_hint: &str,
        extra_notes: Option<&str>,
    ) -> String {
        let mut notes = String::new();
        if let Some(extra) = extra_notes.map(str::trim).filter(|value| !value.is_empty()) {
            notes.push_str(extra);
        }
        if let Some(focus) = self
            .focus
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if !notes.is_empty() {
                notes.push('\n');
            }
            notes.push_str(&format!("Focus: {}", summarize(focus, 220)));
        }
        if !self.progress.is_empty() {
            let recent: Vec<String> = self
                .progress
                .iter()
                .rev()
                .take(4)
                .rev()
                .map(|note| summarize(note, 110))
                .filter(|note| !note.is_empty())
                .collect();
            if !recent.is_empty() {
                if !notes.is_empty() {
                    notes.push('\n');
                }
                notes.push_str(&format!("Progress: {}", recent.join("; ")));
            }
        }
        let mut thread_goal = self.to_thread_goal();
        if self.superseded {
            let objective = summarize(&self.objective, MAX_OBJECTIVE_CHARS);
            thread_goal.goal = if objective.is_empty() {
                "(latest steer superseded the earlier goal)".to_string()
            } else {
                format!("Latest steer (supersedes the earlier goal): {objective}")
            };
            thread_goal.definition_of_done.clear();
            thread_goal.constraints.clear();
        }
        let rendered = crate::agent::goals::render_current_objective(
            &thread_goal,
            phase_hint,
            (!notes.is_empty()).then_some(notes.as_str()),
        );
        if rendered.chars().count() > crate::agent::goals::CURRENT_OBJECTIVE_MAX_CHARS {
            let kept: String = rendered
                .chars()
                .take(crate::agent::goals::CURRENT_OBJECTIVE_MAX_CHARS.saturating_sub(1))
                .collect();
            format!("{kept}…")
        } else {
            rendered
        }
    }

    /// A concrete replan hint when progress or verification demands a change
    /// of approach. `None` while the current approach is healthy or the goal
    /// has been superseded.
    pub fn replan_hint(&self) -> Option<String> {
        if self.superseded {
            return None;
        }
        let focus = self.focus.as_deref()?;
        if focus.starts_with("Change approach") {
            Some(
                "Replan: the current approach is not working. Try a different tool or a \
                 smaller step, verify what you already changed, or report the blocker with \
                 evidence instead of repeating the same call."
                    .to_string(),
            )
        } else if focus.starts_with("Repair the failed verification") {
            Some(
                "Replan: read the verification error, fix the smallest failing cause, then \
                 re-run the focused check once."
                    .to_string(),
            )
        } else {
            None
        }
    }
}

fn clean_items(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

/// True for short follow-up prompts that continue whatever the thread is
/// already doing rather than naming a new task. Keywords are matched as whole
/// words / phrases so ordinary words that merely contain them ("lookup",
/// "broken", "docker") never read as continuation.
fn is_continuation_opening(opening: &str) -> bool {
    let tokens = significant_tokens(opening);
    if tokens.len() <= 2 {
        return true;
    }
    if tokens.len() > 6 {
        return false;
    }
    let words: Vec<String> = opening
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect();
    let word = |needle: &str| words.iter().any(|candidate| candidate == needle);
    let phrase = |needle: &str| {
        let parts: Vec<&str> = needle.split_whitespace().collect();
        words
            .windows(parts.len())
            .any(|window| window.iter().map(String::as_str).eq(parts.iter().copied()))
    };
    word("continue")
        || word("proceed")
        || word("resume")
        || word("yes")
        || word("ok")
        || word("okay")
        || word("approved")
        || word("approve")
        || word("next")
        || phrase("go ahead")
        || phrase("keep going")
        || phrase("carry on")
        || phrase("go on")
        || phrase("do it")
        || phrase("same thing")
        || phrase("next step")
        || phrase("finish it")
        || phrase("finish that")
        || phrase("keep working")
        || phrase("sounds good")
        || phrase("looks good")
}

/// Lowercased meaningful tokens of a prompt/objective: alphanumeric runs of at
/// least three characters that are not common English stopwords.
fn significant_tokens(text: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "you", "your", "our", "are", "was", "were",
        "into", "out", "not", "but", "all", "can", "now", "new", "use", "using", "make", "makes",
        "have", "has", "had", "been", "its", "from", "they", "them", "then", "when", "what",
        "which", "how", "why", "who", "will", "would", "should", "could", "also", "more", "most",
        "some", "any", "one", "two", "please", "just", "very", "really", "only", "about", "after",
        "before", "again", "each", "other", "than", "too", "there", "here", "where", "does", "did",
        "doing", "done", "let", "lets", "need", "needs", "want", "wants", "like", "still", "over",
        "under", "same", "way", "get", "got", "put", "set", "see", "look", "looks",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .map(|part| part.to_ascii_lowercase())
        .filter(|token| token.len() >= 3 && !STOPWORDS.contains(&token.as_str()))
        .collect()
}

fn summarize(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_chars == 0 || collapsed.chars().count() <= max_chars {
        return if max_chars == 0 {
            String::new()
        } else {
            collapsed
        };
    }
    let kept: String = collapsed.chars().take(max_chars - 1).collect();
    format!("{kept}…")
}

fn ensure_dynamic_goal_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS harness_dynamic_goals (
           thread_id TEXT PRIMARY KEY,
           objective TEXT NOT NULL,
           definition_of_done TEXT NOT NULL,
           constraints TEXT NOT NULL,
           focus TEXT,
           progress TEXT NOT NULL,
           superseded INTEGER NOT NULL DEFAULT 0,
           source TEXT NOT NULL DEFAULT '',
           revision INTEGER NOT NULL DEFAULT 0,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS harness_dynamic_goal_revisions (
           thread_id TEXT NOT NULL,
           revision INTEGER NOT NULL,
           objective TEXT NOT NULL,
           definition_of_done TEXT NOT NULL,
           constraints TEXT NOT NULL,
           focus TEXT,
           progress TEXT NOT NULL,
           superseded INTEGER NOT NULL,
           source TEXT NOT NULL,
           reason TEXT NOT NULL,
           created_at_ms INTEGER NOT NULL,
           PRIMARY KEY (thread_id, revision)
         );",
    )
    .map_err(|e| e.to_string())
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_dynamic_goal_schema(&conn)?;
    Ok(conn)
}

fn parse_string_vec(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Vec<String>> {
    let raw: String = row.get(index)?;
    serde_json::from_str::<Vec<String>>(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn read_dynamic_goal_row(
    conn: &Connection,
    thread_id: &str,
) -> Result<Option<DynamicGoal>, String> {
    conn.query_row(
        "SELECT thread_id, objective, definition_of_done, constraints, focus,
                progress, superseded, source, revision, updated_at_ms
         FROM harness_dynamic_goals WHERE thread_id = ?1",
        params![thread_id],
        |row| {
            Ok(DynamicGoal {
                thread_id: row.get(0)?,
                objective: row.get(1)?,
                definition_of_done: parse_string_vec(row, 2)?,
                constraints: parse_string_vec(row, 3)?,
                focus: row.get(4)?,
                progress: parse_string_vec(row, 5)?,
                superseded: row.get::<_, i64>(6)? != 0,
                source: row.get(7)?,
                revision: row.get(8)?,
                updated_at_ms: row.get(9)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn save_dynamic_goal_conn(
    conn: &mut Connection,
    goal: &DynamicGoal,
    reason: &str,
    source: &str,
) -> Result<i64, String> {
    let thread_id = goal.thread_id.trim();
    if thread_id.is_empty() {
        return Err("A dynamic goal needs a thread id".to_string());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let current = read_dynamic_goal_row(&tx, thread_id)?;
    let current_revision = current.as_ref().map(|goal| goal.revision).unwrap_or(0);
    let max_revision: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(revision), 0) FROM harness_dynamic_goal_revisions
             WHERE thread_id = ?1",
            params![thread_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if let Some(existing) = current.as_ref() {
        if existing.same_meaningful_state(goal) {
            let revision = current_revision.max(max_revision);
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(revision);
        }
    }
    let next = current_revision
        .max(max_revision)
        .max(goal.revision)
        .saturating_add(1);
    let created_at_ms = chrono::Utc::now().timestamp_millis();
    let source_clean = source.trim();
    let source_value = if source_clean.is_empty() {
        goal.source.trim()
    } else {
        source_clean
    };
    let reason_clean = reason.trim();
    let dod_json = serde_json::to_string(&goal.definition_of_done).map_err(|e| e.to_string())?;
    let constraints_json = serde_json::to_string(&goal.constraints).map_err(|e| e.to_string())?;
    let progress_json = serde_json::to_string(&goal.progress).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO harness_dynamic_goals
           (thread_id, objective, definition_of_done, constraints, focus, progress,
            superseded, source, revision, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(thread_id) DO UPDATE SET
           objective = excluded.objective,
           definition_of_done = excluded.definition_of_done,
           constraints = excluded.constraints,
           focus = excluded.focus,
           progress = excluded.progress,
           superseded = excluded.superseded,
           source = excluded.source,
           revision = excluded.revision,
           updated_at_ms = excluded.updated_at_ms",
        params![
            thread_id,
            &goal.objective,
            &dod_json,
            &constraints_json,
            goal.focus.as_deref(),
            &progress_json,
            i64::from(goal.superseded),
            source_value,
            next,
            created_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO harness_dynamic_goal_revisions
           (thread_id, revision, objective, definition_of_done, constraints, focus,
            progress, superseded, source, reason, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            thread_id,
            next,
            &goal.objective,
            &dod_json,
            &constraints_json,
            goal.focus.as_deref(),
            &progress_json,
            i64::from(goal.superseded),
            source_value,
            reason_clean,
            created_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(next)
}

fn list_dynamic_goal_revisions_conn(
    conn: &Connection,
    thread_id: &str,
    limit: usize,
) -> Result<Vec<DynamicGoalRevision>, String> {
    let limit = limit.clamp(1, 200) as i64;
    let mut stmt = conn
        .prepare(
            "SELECT thread_id, revision, objective, definition_of_done, constraints,
                    focus, progress, superseded, source, reason, created_at_ms
             FROM harness_dynamic_goal_revisions
             WHERE thread_id = ?1
             ORDER BY revision DESC
             LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![thread_id, limit], |row| {
            Ok(DynamicGoalRevision {
                thread_id: row.get(0)?,
                revision: row.get(1)?,
                objective: row.get(2)?,
                definition_of_done: parse_string_vec(row, 3)?,
                constraints: parse_string_vec(row, 4)?,
                focus: row.get(5)?,
                progress: parse_string_vec(row, 6)?,
                superseded: row.get::<_, i64>(7)? != 0,
                source: row.get(8)?,
                reason: row.get(9)?,
                created_at_ms: row.get(10)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

/// Load the durable dynamic goal for `thread_id`. When no dynamic row exists
/// yet but a durable `ThreadGoal` does, synthesize a goal from it without
/// writing to the database.
pub fn load_dynamic_goal(app: &AppHandle, thread_id: &str) -> Result<Option<DynamicGoal>, String> {
    let thread_id = thread_id.trim();
    if thread_id.is_empty() {
        return Ok(None);
    }
    let conn = db_conn(app)?;
    if let Some(goal) = read_dynamic_goal_row(&conn, thread_id)? {
        return Ok(Some(goal));
    }
    drop(conn);
    match crate::agent::goals::get_goal(app, thread_id)? {
        Some(goal) => {
            let mut dynamic = DynamicGoal::from_goal(Some(&goal), "");
            dynamic.thread_id = thread_id.to_string();
            Ok(Some(dynamic))
        }
        None => Ok(None),
    }
}

/// Persist a dynamic goal as the next revision and append its history row in
/// one immediate transaction. Identical meaningful state is a no-op that
/// returns the current revision. Returns the stored revision.
pub fn save_dynamic_goal(
    app: &AppHandle,
    goal: &DynamicGoal,
    reason: &str,
    source: &str,
) -> Result<i64, String> {
    let mut conn = db_conn(app)?;
    save_dynamic_goal_conn(&mut conn, goal, reason, source)
}

/// Read recent revision snapshots for a thread, newest first.
pub fn list_dynamic_goal_revisions(
    app: &AppHandle,
    thread_id: &str,
    limit: Option<usize>,
) -> Result<Vec<DynamicGoalRevision>, String> {
    let thread_id = thread_id.trim();
    if thread_id.is_empty() {
        return Ok(Vec::new());
    }
    let conn = db_conn(app)?;
    list_dynamic_goal_revisions_conn(&conn, thread_id, limit.unwrap_or(20))
}

#[tauri::command]
pub async fn harness_dynamic_goal_get(
    app_handle: AppHandle,
    thread_id: String,
) -> Result<Option<DynamicGoal>, String> {
    tauri::async_runtime::spawn_blocking(move || load_dynamic_goal(&app_handle, &thread_id))
        .await
        .map_err(|e| format!("harness_dynamic_goal_get join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_dynamic_goal_history(
    app_handle: AppHandle,
    thread_id: String,
    limit: Option<usize>,
) -> Result<Vec<DynamicGoalRevision>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        list_dynamic_goal_revisions(&app_handle, &thread_id, limit)
    })
    .await
    .map_err(|e| format!("harness_dynamic_goal_history join failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread_goal() -> ThreadGoal {
        ThreadGoal {
            thread_id: "thread-1".to_string(),
            goal: "ship the parser fix".to_string(),
            definition_of_done: vec!["parser fix".to_string(), "tests pass".to_string()],
            constraints: vec!["no network".to_string()],
            side_notes: vec!["note".to_string()],
            updated_at_ms: 7,
        }
    }

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_dynamic_goal_schema(&conn).expect("schema");
        conn
    }

    #[test]
    fn from_goal_copies_the_thread_baseline_and_falls_back_to_opening() {
        let goal = thread_goal();
        let dynamic = DynamicGoal::from_goal(Some(&goal), "opening prompt");
        assert_eq!(dynamic.thread_id, "thread-1");
        assert_eq!(dynamic.objective, "ship the parser fix");
        assert_eq!(dynamic.definition_of_done, vec!["parser fix", "tests pass"]);
        assert_eq!(dynamic.constraints, vec!["no network"]);
        assert!(!dynamic.superseded);
        assert_eq!(dynamic.source, "goal");
        assert_eq!(dynamic.revision, 0);

        let opening = DynamicGoal::from_goal(None, "  fix the build  ");
        assert_eq!(opening.objective, "fix the build");
        assert!(opening.definition_of_done.is_empty());
        assert_eq!(opening.source, "opening");
    }

    #[test]
    fn corrective_steer_updates_focus_constraints_and_progress_without_duplicates() {
        let goal = thread_goal();
        let mut dynamic = DynamicGoal::from_goal(Some(&goal), "opening");
        let steer = "use the token bucket instead of the lock";
        assert!(dynamic.apply_steer(steer, true, false, None));
        assert!(dynamic
            .focus
            .as_deref()
            .unwrap()
            .starts_with("Apply user correction:"));
        assert!(dynamic
            .constraints
            .iter()
            .any(|item| item.contains("token bucket")));
        assert!(dynamic
            .progress
            .iter()
            .any(|note| note.contains("User correction:")));
        assert!(!dynamic.superseded);
        let before_progress = dynamic.progress.clone();
        let before_constraints = dynamic.constraints.clone();
        assert!(!dynamic.apply_steer(steer, true, false, None));
        assert_eq!(dynamic.progress, before_progress);
        assert_eq!(dynamic.constraints, before_constraints);
        // Plain non-corrective, non-superseding steers are not objective edits.
        assert!(!dynamic.apply_steer("continue", false, false, None));
        assert!(dynamic.progress.len() <= MAX_PROGRESS_NOTES);
    }

    #[test]
    fn superseding_steer_replaces_objective_and_sets_answer_focus() {
        let goal = thread_goal();
        let mut dynamic = DynamicGoal::from_goal(Some(&goal), "opening");
        assert!(dynamic.apply_steer(
            "nvm stop that and instead run tests",
            false,
            true,
            Some("run tests")
        ));
        assert_eq!(dynamic.objective, "run tests");
        assert!(dynamic.superseded);
        assert_eq!(dynamic.focus.as_deref(), Some(SUPERSEDED_FOCUS));
        assert!(dynamic
            .progress
            .iter()
            .any(|note| note.contains("superseded")));
        // A pure withdrawal still supersedes, with the steer itself as direction.
        let mut withdrawn = DynamicGoal::from_goal(Some(&goal), "opening");
        assert!(withdrawn.apply_steer("nvm it works now", false, true, None));
        assert_eq!(withdrawn.objective, "nvm it works now");
        assert!(withdrawn.superseded);
        assert_eq!(withdrawn.replan_hint(), None);
    }

    #[test]
    fn progress_records_evidence_escalates_repeated_failures_and_is_bounded() {
        let goal = thread_goal();
        let mut dynamic = DynamicGoal::from_goal(Some(&goal), "opening");
        let observation = ProgressObservation {
            files_changed: 2,
            verification_passed: Some(false),
            verification_detail: Some("tests failed".to_string()),
            tool_successes: 0,
            tool_failures: 3,
            unproductive_streak: 2,
            ledger_accepted: 0,
            ledger_open: 2,
            stage: "verify".to_string(),
        };
        assert!(dynamic.observe_progress(&observation));
        assert!(dynamic
            .progress
            .iter()
            .any(|note| note == "Files changed: 2"));
        assert!(dynamic
            .progress
            .iter()
            .any(|note| note.starts_with("Verification failed")));
        assert!(dynamic
            .focus
            .as_deref()
            .unwrap()
            .starts_with("Change approach"));
        let hint = dynamic.replan_hint().expect("replan hint");
        assert!(hint.starts_with("Replan:"));
        // Identical evidence does not churn state.
        assert!(!dynamic.observe_progress(&observation));
        // Verification recovery clears the repair/change-approach focus.
        assert!(dynamic.observe_progress(&ProgressObservation {
            files_changed: 2,
            verification_passed: Some(true),
            verification_detail: None,
            tool_successes: 4,
            tool_failures: 3,
            unproductive_streak: 0,
            ledger_accepted: 2,
            ledger_open: 0,
            stage: "verify".to_string(),
        }));
        assert!(dynamic.focus.is_none());
        assert!(dynamic
            .progress
            .iter()
            .any(|note| note == "Verification passed"));
        assert!(dynamic
            .progress
            .iter()
            .any(|note| note == "Ledger accepted all 2 criteria"));
        assert!(dynamic.replan_hint().is_none());

        // Bounded progress: old notes drop off the front and identical notes
        // never duplicate.
        for count in 3..40 {
            dynamic.observe_progress(&ProgressObservation {
                files_changed: count,
                stage: format!("stage-{count}"),
                ..ProgressObservation::default()
            });
        }
        assert_eq!(dynamic.progress.len(), MAX_PROGRESS_NOTES);
        let mut unique = dynamic.progress.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), dynamic.progress.len());
        assert!(dynamic
            .progress
            .iter()
            .any(|note| note == "Files changed: 39"));
        assert!(dynamic.progress.last().unwrap().contains("stage-39"));
    }

    #[test]
    fn render_objective_includes_focus_progress_and_stays_capped() {
        let goal = thread_goal();
        let mut dynamic = DynamicGoal::from_goal(Some(&goal), "opening");
        dynamic.apply_steer("actually keep the old parser", true, false, None);
        dynamic.observe_progress(&ProgressObservation {
            files_changed: 1,
            unproductive_streak: 2,
            tool_failures: 3,
            stage: "build".to_string(),
            ..ProgressObservation::default()
        });
        let section = dynamic.render_objective();
        assert!(section.starts_with("## Current objective"));
        assert!(section.contains("1. parser fix"));
        assert!(section.contains("Constraints: no network"));
        assert!(section.contains("Focus: Change approach"));
        assert!(section.contains("Progress:"));
        assert!(section.chars().count() <= crate::agent::goals::CURRENT_OBJECTIVE_MAX_CHARS);

        // Superseded goals suppress old DoD/constraints.
        let mut superseded = dynamic.clone();
        superseded.apply_steer(
            "nvm stop that and instead run tests",
            false,
            true,
            Some("run tests"),
        );
        let section = superseded.render_objective();
        assert!(section.contains("Latest steer (supersedes the earlier goal): run tests"));
        assert!(!section.contains("parser fix"));
        assert!(!section.contains("Constraints: no network"));
        assert!(section.chars().count() <= crate::agent::goals::CURRENT_OBJECTIVE_MAX_CHARS);

        // Huge inputs remain bounded and char-safe.
        let mut huge = DynamicGoal::from_goal(None, &"objective ".repeat(2_000));
        huge.definition_of_done = (0..30)
            .map(|index| format!("item {index} ").repeat(80))
            .collect();
        huge.constraints = vec!["c".repeat(2_000)];
        huge.focus = Some("f".repeat(2_000));
        huge.progress = (0..MAX_PROGRESS_NOTES)
            .map(|index| format!("{index} {}", "p".repeat(500)))
            .collect();
        let section = huge.render_objective();
        assert!(section.chars().count() <= crate::agent::goals::CURRENT_OBJECTIVE_MAX_CHARS);
        assert!(section.is_char_boundary(section.len()));
    }

    #[test]
    fn persistence_increments_revisions_and_keeps_history() {
        let mut conn = conn();
        let goal = thread_goal();
        let mut dynamic = DynamicGoal::from_goal(Some(&goal), "opening");
        dynamic.thread_id = "thread-1".to_string();
        let rev1 = save_dynamic_goal_conn(&mut conn, &dynamic, "run_start", "goal").unwrap();
        assert_eq!(rev1, 1);
        let stored = read_dynamic_goal_row(&conn, "thread-1").unwrap().unwrap();
        assert_eq!(stored.revision, 1);
        assert_eq!(stored.objective, "ship the parser fix");
        assert_eq!(stored.definition_of_done, vec!["parser fix", "tests pass"]);
        // Saving identical meaningful state does not bump or append history.
        assert_eq!(
            save_dynamic_goal_conn(&mut conn, &dynamic, "repeat", "runtime").unwrap(),
            1
        );
        // A meaningful change appends the next revision.
        assert!(dynamic.apply_steer("actually keep the old parser", true, false, None));
        let rev2 = save_dynamic_goal_conn(&mut conn, &dynamic, "steer", "steer").unwrap();
        assert_eq!(rev2, 2);
        assert!(dynamic.apply_steer("nvm instead run tests", false, true, Some("run tests")));
        let rev3 = save_dynamic_goal_conn(&mut conn, &dynamic, "steer", "steer").unwrap();
        assert_eq!(rev3, 3);
        let revisions = list_dynamic_goal_revisions_conn(&conn, "thread-1", 10).unwrap();
        assert_eq!(revisions.len(), 3);
        assert_eq!(revisions[0].revision, 3);
        assert!(revisions[0].superseded);
        assert_eq!(revisions[0].objective, "run tests");
        assert_eq!(revisions[0].reason, "steer");
        assert_eq!(revisions[0].source, "steer");
        assert_eq!(revisions[1].revision, 2);
        assert!(!revisions[1].superseded);
        assert_eq!(revisions[2].revision, 1);
        assert_eq!(revisions[2].reason, "run_start");
        assert!(revisions[2].focus.is_none());
        // Limit is honored.
        assert_eq!(
            list_dynamic_goal_revisions_conn(&conn, "thread-1", 1)
                .unwrap()
                .len(),
            1
        );
        // Schema setup is idempotent and additive.
        ensure_dynamic_goal_schema(&conn).unwrap();
        assert_eq!(
            list_dynamic_goal_revisions_conn(&conn, "thread-1", 10)
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn resume_for_run_resets_an_unrelated_stale_goal() {
        // Previous run's goal came from its opening prompt (no baseline goal)
        // and carries run-scoped pressure from that run.
        let mut stale = DynamicGoal::from_goal(None, "fix the parser regression");
        stale.thread_id = "thread-1".to_string();
        stale.revision = 4;
        stale.focus = Some(VERIFY_REPAIR_FOCUS.to_string());
        stale
            .progress
            .push("Verification failed: tests failed".to_string());
        let started = DynamicGoal::resume_for_run(
            Some(stale),
            None,
            "add a dark mode toggle to the settings screen",
            "thread-1",
        );
        assert_eq!(started.persist_reason, Some("stale_goal_reset"));
        assert_eq!(
            started.goal.objective,
            "add a dark mode toggle to the settings screen"
        );
        assert!(started.goal.definition_of_done.is_empty());
        assert!(started.goal.focus.is_none());
        assert!(started.goal.progress.is_empty());
        assert!(!started.goal.superseded);
        assert_eq!(started.goal.thread_id, "thread-1");

        // A durable baseline goal still governs an unrelated prompt: the
        // reset rebuilds from the baseline contract.
        let baseline = thread_goal();
        let started = DynamicGoal::resume_for_run(
            Some(DynamicGoal::from_goal(None, "fix the parser regression")),
            Some(&baseline),
            "add a dark mode toggle",
            "thread-1",
        );
        assert_eq!(started.persist_reason, Some("stale_goal_reset"));
        assert_eq!(started.goal.objective, "ship the parser fix");
        assert_eq!(
            started.goal.definition_of_done,
            vec!["parser fix", "tests pass"]
        );
        assert_eq!(started.goal.source, "goal");

        // Words that merely contain a continuation keyword ("lookup") are
        // not continuations.
        let stale = DynamicGoal::from_goal(None, "fix the parser regression");
        let started = DynamicGoal::resume_for_run(
            Some(stale),
            None,
            "lookup the token bucket in settings",
            "thread-1",
        );
        assert_eq!(started.persist_reason, Some("stale_goal_reset"));
        assert_eq!(
            started.goal.objective,
            "lookup the token bucket in settings"
        );
    }

    #[test]
    fn resume_for_run_keeps_a_related_goal_but_drops_previous_run_pressure() {
        let goal = thread_goal();
        let mut previous = DynamicGoal::from_goal(Some(&goal), "ship the parser fix");
        previous.revision = 2;
        previous.focus = Some(VERIFY_REPAIR_FOCUS.to_string());
        previous.progress.push("Files changed: 1".to_string());
        let started = DynamicGoal::resume_for_run(
            Some(previous),
            Some(&goal),
            "also add regression tests for the parser",
            "thread-1",
        );
        assert_eq!(started.persist_reason, Some("run_start"));
        assert_eq!(started.goal.objective, "ship the parser fix");
        assert_eq!(
            started.goal.definition_of_done,
            vec!["parser fix", "tests pass"]
        );
        assert!(
            started.goal.focus.is_none(),
            "stale repair focus must not leak"
        );
        assert!(started.goal.progress.is_empty());
        assert!(started.goal.replan_hint().is_none());

        // A short continuation keeps the goal too.
        let mut previous = DynamicGoal::from_goal(None, "fix the parser regression");
        previous.revision = 1;
        let started = DynamicGoal::resume_for_run(Some(previous), None, "continue", "thread-1");
        assert_eq!(started.persist_reason, None);
        assert_eq!(started.goal.objective, "fix the parser regression");

        // A clean stored goal with no run pressure needs no new revision.
        let mut clean = DynamicGoal::from_goal(Some(&goal), "ship the parser fix");
        clean.revision = 2;
        let started = DynamicGoal::resume_for_run(
            Some(clean),
            Some(&goal),
            "continue the parser fix",
            "thread-1",
        );
        assert_eq!(started.persist_reason, None);
        assert_eq!(started.goal.objective, "ship the parser fix");
    }

    #[test]
    fn resume_for_run_keeps_superseded_steer_direction_without_the_retired_dod() {
        let goal = thread_goal();
        let mut superseded = DynamicGoal::from_goal(Some(&goal), "ship the parser fix");
        superseded.revision = 3;
        assert!(superseded.apply_steer(
            "nvm instead write the migration guide",
            false,
            true,
            Some("write the migration guide")
        ));
        assert!(superseded.superseded);
        assert!(!superseded.definition_of_done.is_empty());
        let started = DynamicGoal::resume_for_run(
            Some(superseded),
            Some(&goal),
            "write the migration guide",
            "thread-1",
        );
        assert_eq!(started.persist_reason, Some("stale_goal_reset"));
        assert_eq!(started.goal.objective, "write the migration guide");
        assert!(!started.goal.superseded, "supersession is run-scoped");
        assert!(
            started.goal.definition_of_done.is_empty(),
            "the retired goal's DoD must not come back"
        );
        assert!(started.goal.constraints.is_empty());
        assert!(started.goal.focus.is_none());
        assert!(started.goal.progress.is_empty());
    }

    #[test]
    fn resume_for_run_keeps_run_state_when_resuming_without_a_new_opening() {
        let goal = thread_goal();
        let mut previous = DynamicGoal::from_goal(Some(&goal), "ship the parser fix");
        previous.revision = 2;
        previous.focus = Some(VERIFY_REPAIR_FOCUS.to_string());
        previous
            .progress
            .push("Verification failed: tests failed".to_string());
        let started = DynamicGoal::resume_for_run(Some(previous), Some(&goal), "  ", "thread-1");
        assert_eq!(started.persist_reason, None);
        assert!(
            started.goal.focus.is_some(),
            "a recovery resume keeps its focus"
        );
        assert_eq!(started.goal.progress.len(), 1);
        assert_eq!(started.goal.revision, 2);
    }

    #[test]
    fn resume_for_run_synthesizes_a_fresh_goal_when_none_is_stored() {
        let goal = thread_goal();
        let started = DynamicGoal::resume_for_run(None, Some(&goal), "ship the parser fix", "t9");
        assert_eq!(started.persist_reason, Some("run_start"));
        assert_eq!(started.goal.thread_id, "t9");
        assert_eq!(started.goal.objective, "ship the parser fix");
        assert_eq!(started.goal.revision, 0);
    }
}
