//! Thread-scoped goal and definition-of-done.
//!
//! The goal is not a chat message: it is state that is pinned into every turn
//! and survives a follow-up session. Keeping it in its own table is what makes
//! `/goal` and `/btw` meaningful instead of being another prompt the model can
//! forget.

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ThreadGoal {
    pub thread_id: String,
    pub goal: String,
    pub definition_of_done: Vec<String>,
    pub constraints: Vec<String>,
    pub side_notes: Vec<String>,
    pub updated_at_ms: i64,
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_goal_schema(&conn)?;
    Ok(conn)
}

/// Create the goal table when needed and add `requirement_revision` to
/// databases that predate it.
///
/// The upgrade is additive and in place: `ADD COLUMN` with a constant default
/// leaves every existing row intact and gives it revision 0 (no requirement
/// revision recorded yet). It is also idempotent and safe when another pooled
/// connection races the same ALTER.
fn ensure_goal_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS harness_thread_goals (
           thread_id TEXT PRIMARY KEY,
           goal TEXT NOT NULL,
           definition_of_done TEXT NOT NULL,
           constraints TEXT NOT NULL,
           side_notes TEXT NOT NULL,
           updated_at_ms INTEGER NOT NULL,
           requirement_revision INTEGER NOT NULL DEFAULT 0
         );",
    )
    .map_err(|e| e.to_string())?;
    if has_revision_column(conn)? {
        return Ok(());
    }
    match conn.execute_batch(
        "ALTER TABLE harness_thread_goals
           ADD COLUMN requirement_revision INTEGER NOT NULL DEFAULT 0;",
    ) {
        Ok(()) => Ok(()),
        // Another connection may have added the column between the check and
        // the ALTER; only surface the error if the column is still missing.
        Err(e) => {
            if has_revision_column(conn)? {
                Ok(())
            } else {
                Err(e.to_string())
            }
        }
    }
}

fn has_revision_column(conn: &Connection) -> Result<bool, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('harness_thread_goals')
         WHERE name = 'requirement_revision'",
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .map_err(|e| e.to_string())
}

pub fn get_goal(app: &AppHandle, thread_id: &str) -> Result<Option<ThreadGoal>, String> {
    get_goal_snapshot(app, thread_id).map(|(goal, _)| goal)
}

/// Read the goal and its requirement revision together.
///
/// A thread with no row reads as `(None, 0)`. The revision is monotonic: it
/// only moves when the requirement fields (goal text, definition of done,
/// constraints) change, never for side notes and never backwards.
pub fn get_goal_snapshot(
    app: &AppHandle,
    thread_id: &str,
) -> Result<(Option<ThreadGoal>, i64), String> {
    if thread_id.trim().is_empty() {
        return Ok((None, 0));
    }
    let conn = db_conn(app)?;
    read_goal_snapshot(&conn, thread_id)
}

fn read_goal_snapshot(
    conn: &Connection,
    thread_id: &str,
) -> Result<(Option<ThreadGoal>, i64), String> {
    conn.query_row(
        "SELECT thread_id, goal, definition_of_done, constraints, side_notes,
                updated_at_ms, requirement_revision
         FROM harness_thread_goals WHERE thread_id = ?1",
        params![thread_id],
        |row| {
            let parse = |index: usize| {
                serde_json::from_str::<Vec<String>>(&row.get::<_, String>(index)?).map_err(
                    |error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            index,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    },
                )
            };
            Ok((
                Some(ThreadGoal {
                    thread_id: row.get(0)?,
                    goal: row.get(1)?,
                    definition_of_done: parse(2)?,
                    constraints: parse(3)?,
                    side_notes: parse(4)?,
                    updated_at_ms: row.get(5)?,
                }),
                row.get(6)?,
            ))
        },
    )
    .optional()
    .map(|row| row.unwrap_or((None, 0)))
    .map_err(|e| e.to_string())
}

/// Run `accept` only while the thread's requirement revision is still
/// `expected`.
///
/// The revision read and the closure share one short `BEGIN IMMEDIATE`
/// transaction, so no requirement write can land between them: either the
/// revision matches and `accept` arbitrates the in-memory completion, or the
/// call is stale and returns `Ok(None)`. A thread with no row counts as
/// revision 0. The transaction is read-only and is released by drop
/// (rollback). `accept` must only do in-memory work - no database access and
/// no await - because it runs while the write lock is held. Any storage error
/// fails closed with `Err`.
pub(crate) fn with_current_requirements<T>(
    app: &AppHandle,
    thread_id: &str,
    expected: i64,
    accept: impl FnOnce() -> T,
) -> Result<Option<T>, String> {
    let mut conn = db_conn(app)?;
    with_current_requirements_conn(&mut conn, thread_id, expected, accept)
}

fn with_current_requirements_conn<T>(
    conn: &mut Connection,
    thread_id: &str,
    expected: i64,
    accept: impl FnOnce() -> T,
) -> Result<Option<T>, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let current = tx
        .query_row(
            "SELECT requirement_revision FROM harness_thread_goals WHERE thread_id = ?1",
            params![thread_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or(0);
    if current != expected {
        return Ok(None);
    }
    let accepted = accept();
    // Read-only arbitration: dropping the transaction rolls it back and
    // releases the lock before the caller continues.
    drop(tx);
    Ok(Some(accepted))
}

/// Replace the goal state. Empty fields clear that field; the row itself is
/// kept so the UI can show "Goal cleared" rather than silently forgetting it.
pub fn set_goal(
    app: &AppHandle,
    thread_id: &str,
    goal: &str,
    definition_of_done: Vec<String>,
    constraints: Vec<String>,
    side_notes: Vec<String>,
) -> Result<ThreadGoal, String> {
    if thread_id.trim().is_empty() {
        return Err("A goal needs a thread id".to_string());
    }
    let value = ThreadGoal {
        thread_id: thread_id.to_string(),
        goal: goal.trim().to_string(),
        definition_of_done: clean(definition_of_done),
        constraints: clean(constraints),
        side_notes: clean(side_notes),
        updated_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    let conn = db_conn(app)?;
    write_goal(&conn, &value)?;
    Ok(value)
}

/// Commit a goal state and return its requirement revision.
///
/// The compare-and-bump happens inside one UPSERT, so it is atomic across the
/// pooled connections: concurrent writers can never lose an increment and the
/// revision can never move backwards. Only the requirement fields are
/// compared; a side-note-only edit rewrites the row but keeps the revision.
/// A brand-new row starts at revision 1 when it carries requirements and 0
/// when it only carries side notes.
fn write_goal(conn: &Connection, value: &ThreadGoal) -> Result<i64, String> {
    conn.query_row(
        "INSERT INTO harness_thread_goals
           (thread_id, goal, definition_of_done, constraints, side_notes,
            updated_at_ms, requirement_revision)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(thread_id) DO UPDATE SET
           requirement_revision = harness_thread_goals.requirement_revision
             + CASE
                 WHEN harness_thread_goals.goal IS NOT excluded.goal
                   OR harness_thread_goals.definition_of_done IS NOT excluded.definition_of_done
                   OR harness_thread_goals.constraints IS NOT excluded.constraints
                 THEN 1 ELSE 0
               END,
           goal = excluded.goal,
           definition_of_done = excluded.definition_of_done,
           constraints = excluded.constraints,
           side_notes = excluded.side_notes,
           updated_at_ms = excluded.updated_at_ms
         RETURNING requirement_revision",
        params![
            &value.thread_id,
            &value.goal,
            serde_json::to_string(&value.definition_of_done).map_err(|e| e.to_string())?,
            serde_json::to_string(&value.constraints).map_err(|e| e.to_string())?,
            serde_json::to_string(&value.side_notes).map_err(|e| e.to_string())?,
            value.updated_at_ms,
            i64::from(has_requirements(value)),
        ],
        |row| row.get::<_, i64>(0),
    )
    .map_err(|e| e.to_string())
}

fn has_requirements(goal: &ThreadGoal) -> bool {
    !goal.goal.is_empty() || !goal.definition_of_done.is_empty() || !goal.constraints.is_empty()
}

fn clean(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Render the goal as a stable prompt block. Empty when no goal is set.
pub fn render_goal_block(goal: &ThreadGoal) -> String {
    if goal.goal.is_empty()
        && goal.definition_of_done.is_empty()
        && goal.constraints.is_empty()
        && goal.side_notes.is_empty()
    {
        return String::new();
    }
    let mut out = String::from("## Thread Goal\n");
    if goal.goal.is_empty() {
        out.push_str("(no goal text set)\n");
    } else {
        out.push_str(&goal.goal);
        out.push('\n');
    }
    if !goal.definition_of_done.is_empty() {
        out.push_str("\n## Definition of Done\n");
        for item in &goal.definition_of_done {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if !goal.constraints.is_empty() {
        out.push_str("\n## Constraints\n");
        for item in &goal.constraints {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if !goal.side_notes.is_empty() {
        out.push_str("\n## Side Notes (not new objectives)\n");
        for item in &goal.side_notes {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if !goal.definition_of_done.is_empty() {
        out.push_str(
            "\nBefore setting done:true, end with a `## Goal check` section. Every item above needs a line like `- [x] <item> — evidence (file:line, command, or test result)`. Use `- [ ] <item> — blocked: reason` only when it cannot be done.\n",
        );
    }
    out
}

/// Character cap for the merged "Current objective" section.
pub const CURRENT_OBJECTIVE_MAX_CHARS: usize = 1_200;

const OBJECTIVE_MAX_GOAL_CHARS: usize = 400;
const OBJECTIVE_MAX_ITEM_CHARS: usize = 200;
const OBJECTIVE_MAX_PHASE_CHARS: usize = 200;
const OBJECTIVE_MAX_NOTE_CHARS: usize = 240;
/// One citation line that satisfies both final-answer gates: the goal check
/// wants `<item> — <proof>` and the ledger wants a `[call:<id>]` citation on
/// the same line, so the evidence clause sits between the criterion and the
/// call citation.
const OBJECTIVE_CITATION_LINE: &str = "Citation: `- [x] <criterion> — evidence \
(file:line, command, test) [call:<id>]`; `- [ ] <criterion> — blocked: reason`.";

/// Collapse one field to a single line (whitespace runs become one space).
fn objective_collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Truncate to at most `max` chars, char-boundary safe; the ellipsis counts
/// toward the cap.
fn objective_truncate(text: &str, max: usize) -> String {
    if max == 0 || text.chars().count() <= max {
        return if max == 0 {
            String::new()
        } else {
            text.to_string()
        };
    }
    let kept: String = text.chars().take(max - 1).collect();
    format!("{kept}…")
}

/// Render the one compact objective section for a turn: goal, run-scoped
/// requirement notes, numbered definition of done, constraints and side
/// notes (as budget allows), then the phase hint and the single citation
/// format. The footer is reserved first, so the cap can never eat the
/// citation line; the result is always at most
/// [`CURRENT_OBJECTIVE_MAX_CHARS`] chars. Empty when the goal carries no
/// requirements and there are no notes.
///
/// This supersedes the separate goal block, phase-guidance next-step text and
/// ledger citation line for goal-bearing runs; [`render_goal_block`] is
/// unchanged for its existing callers.
pub fn render_current_objective(
    goal: &ThreadGoal,
    phase_hint: &str,
    requirement_notes: Option<&str>,
) -> String {
    let goal_text = objective_collapse(&goal.goal);
    let notes: Vec<String> = requirement_notes
        .unwrap_or_default()
        .lines()
        .map(objective_collapse)
        .filter(|line| !line.is_empty())
        .collect();
    if goal_text.is_empty()
        && goal.definition_of_done.is_empty()
        && goal.constraints.is_empty()
        && goal.side_notes.is_empty()
        && notes.is_empty()
    {
        return String::new();
    }

    let phase = objective_truncate(&objective_collapse(phase_hint), OBJECTIVE_MAX_PHASE_CHARS);
    let mut footer = String::new();
    if !phase.is_empty() {
        footer.push_str(&format!("Phase: {phase}"));
    }
    if !footer.is_empty() {
        footer.push('\n');
    }
    footer.push_str(OBJECTIVE_CITATION_LINE);
    let budget = CURRENT_OBJECTIVE_MAX_CHARS.saturating_sub(footer.chars().count() + 1);

    let mut out = String::from("## Current objective");
    let mut used = out.chars().count();
    let mut try_push = |out: &mut String, used: &mut usize, line: &str| -> bool {
        let cost = line.chars().count() + 1;
        if *used + cost > budget {
            return false;
        }
        out.push('\n');
        out.push_str(line);
        *used += cost;
        true
    };

    if goal_text.is_empty() {
        try_push(&mut out, &mut used, "(no goal text set)");
    } else {
        let line = objective_truncate(&goal_text, OBJECTIVE_MAX_GOAL_CHARS);
        if !try_push(&mut out, &mut used, &line) {
            let fit = budget.saturating_sub(used + 1);
            if fit >= 16 {
                let line = objective_truncate(&goal_text, fit);
                try_push(&mut out, &mut used, &line);
            }
        }
    }
    for note in &notes {
        let line = objective_truncate(note, OBJECTIVE_MAX_NOTE_CHARS);
        try_push(&mut out, &mut used, &line);
    }
    if !goal.definition_of_done.is_empty() {
        try_push(&mut out, &mut used, "Definition of done:");
        let mut omitted = 0usize;
        for (index, item) in goal.definition_of_done.iter().enumerate() {
            let item = objective_collapse(item);
            if item.is_empty() {
                continue;
            }
            let line = format!(
                "{}. {}",
                index + 1,
                objective_truncate(&item, OBJECTIVE_MAX_ITEM_CHARS)
            );
            if !try_push(&mut out, &mut used, &line) {
                omitted += 1;
            }
        }
        if omitted > 0 {
            let line = format!("… (+{omitted} more)");
            try_push(&mut out, &mut used, &line);
        }
    }
    if !goal.constraints.is_empty() {
        let joined = goal
            .constraints
            .iter()
            .map(|item| objective_collapse(item))
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        if !joined.is_empty() {
            let line = objective_truncate(&format!("Constraints: {joined}"), 240);
            try_push(&mut out, &mut used, &line);
        }
    }
    if !goal.side_notes.is_empty() {
        let joined = goal
            .side_notes
            .iter()
            .map(|item| objective_collapse(item))
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        if !joined.is_empty() {
            let line = objective_truncate(&format!("Side notes (not objectives): {joined}"), 240);
            try_push(&mut out, &mut used, &line);
        }
    }

    out.push('\n');
    out.push_str(&footer);
    if out.chars().count() > CURRENT_OBJECTIVE_MAX_CHARS {
        objective_truncate(&out, CURRENT_OBJECTIVE_MAX_CHARS)
    } else {
        out
    }
}

/// Cheap heuristic: does this steer read as a correction to the objective
/// rather than a continuation or a question? True for an explicit
/// correction cue ("instead", "actually", "don't"/"do not", "use X not Y")
/// or a long steer (>80 chars), which is treated as carrying a requirement.
/// Guidance only: it never gates a tool or rewrites the stored goal.
pub fn steer_implies_objective_correction(steer: &str) -> bool {
    let normalized = steer
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if normalized.is_empty() {
        return false;
    }
    if normalized.chars().count() > 80 {
        return true;
    }
    normalized.contains("instead")
        || normalized.contains("actually")
        || normalized.contains("don't")
        || normalized.contains("dont")
        || normalized.contains("do not")
        || (normalized.contains("use ") && normalized.contains(" not "))
}

/// One-line summary of a steer: whitespace collapsed, capped at `max_chars`
/// chars (char-boundary safe).
pub fn summarize_steer(steer: &str, max_chars: usize) -> String {
    objective_truncate(&objective_collapse(steer), max_chars)
}

#[tauri::command]
pub async fn harness_thread_goal_get(
    app_handle: AppHandle,
    thread_id: String,
) -> Result<Option<ThreadGoal>, String> {
    tauri::async_runtime::spawn_blocking(move || get_goal(&app_handle, &thread_id))
        .await
        .map_err(|e| format!("harness_thread_goal_get join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_thread_goal_set(
    app_handle: AppHandle,
    thread_id: String,
    goal: String,
    definition_of_done: Vec<String>,
    constraints: Vec<String>,
    side_notes: Vec<String>,
) -> Result<ThreadGoal, String> {
    tauri::async_runtime::spawn_blocking(move || {
        set_goal(
            &app_handle,
            &thread_id,
            &goal,
            definition_of_done,
            constraints,
            side_notes,
        )
    })
    .await
    .map_err(|e| format!("harness_thread_goal_set join failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_goal_schema(&conn).expect("schema");
        conn
    }

    fn goal(
        thread: &str,
        text: &str,
        done: &[&str],
        constraints: &[&str],
        notes: &[&str],
    ) -> ThreadGoal {
        ThreadGoal {
            thread_id: thread.to_string(),
            goal: text.to_string(),
            definition_of_done: done.iter().map(|s| s.to_string()).collect(),
            constraints: constraints.iter().map(|s| s.to_string()).collect(),
            side_notes: notes.iter().map(|s| s.to_string()).collect(),
            updated_at_ms: 1,
        }
    }

    fn revision(conn: &Connection, thread: &str) -> i64 {
        read_goal_snapshot(conn, thread).expect("snapshot").1
    }

    /// Commit a state and return its revision.
    fn set(conn: &Connection, g: ThreadGoal) -> i64 {
        write_goal(conn, &g).expect("write goal")
    }

    #[test]
    fn old_database_upgrades_in_place() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"CREATE TABLE harness_thread_goals (
                 thread_id TEXT PRIMARY KEY,
                 goal TEXT NOT NULL,
                 definition_of_done TEXT NOT NULL,
                 constraints TEXT NOT NULL,
                 side_notes TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
               );
               INSERT INTO harness_thread_goals VALUES
                 ('legacy', 'old goal', '["done"]', '[]', '["note"]', 7);"#,
        )
        .unwrap();

        ensure_goal_schema(&conn).unwrap();

        assert!(has_revision_column(&conn).unwrap());
        let (stored, rev) = read_goal_snapshot(&conn, "legacy").unwrap();
        let stored = stored.expect("legacy row survives");
        assert_eq!(stored.goal, "old goal");
        assert_eq!(stored.definition_of_done, vec!["done".to_string()]);
        assert_eq!(stored.side_notes, vec!["note".to_string()]);
        assert_eq!(stored.updated_at_ms, 7);
        assert_eq!(rev, 0);

        // Idempotent: a second run keeps the data and does not add a column.
        ensure_goal_schema(&conn).unwrap();
        assert_eq!(revision(&conn, "legacy"), 0);

        // The first requirement change after the upgrade starts from 0.
        assert_eq!(
            write_goal(
                &conn,
                &goal("legacy", "new goal", &["done"], &[], &["note"])
            )
            .unwrap(),
            1
        );
    }

    #[test]
    fn missing_thread_reads_none_zero() {
        let conn = conn();
        let (stored, rev) = read_goal_snapshot(&conn, "nope").unwrap();
        assert!(stored.is_none());
        assert_eq!(rev, 0);
    }

    #[test]
    fn first_requirement_set_is_revision_one() {
        let conn = conn();
        assert_eq!(
            write_goal(&conn, &goal("t", "ship", &["tests"], &[], &[])).unwrap(),
            1
        );
    }

    #[test]
    fn identical_requirements_keep_revision() {
        let conn = conn();
        let state = goal("t", "ship", &["tests"], &[], &[]);
        assert_eq!(write_goal(&conn, &state).unwrap(), 1);
        assert_eq!(write_goal(&conn, &state).unwrap(), 1);
    }

    #[test]
    fn side_note_only_change_keeps_revision() {
        let conn = conn();
        assert_eq!(
            write_goal(&conn, &goal("t", "ship", &["tests"], &[], &[])).unwrap(),
            1
        );
        assert_eq!(
            write_goal(&conn, &goal("t", "ship", &["tests"], &[], &["reminder"])).unwrap(),
            1
        );
        let (stored, rev) = read_goal_snapshot(&conn, "t").unwrap();
        assert_eq!(rev, 1);
        assert_eq!(stored.unwrap().side_notes, vec!["reminder".to_string()]);
    }

    #[test]
    fn requirement_changes_bump_revision() {
        let conn = conn();
        assert_eq!(
            write_goal(&conn, &goal("t", "ship", &["tests"], &[], &[])).unwrap(),
            1
        );
        assert_eq!(
            write_goal(&conn, &goal("t", "ship", &["tests", "review"], &[], &[])).unwrap(),
            2
        );
        assert_eq!(
            write_goal(
                &conn,
                &goal("t", "ship", &["tests", "review"], &["no network"], &[])
            )
            .unwrap(),
            3
        );
        assert_eq!(
            write_goal(
                &conn,
                &goal("t", "ship it", &["tests", "review"], &["no network"], &[])
            )
            .unwrap(),
            4
        );
    }

    #[test]
    fn revision_is_monotonic_when_a_goal_reverts() {
        let conn = conn();
        assert_eq!(
            write_goal(&conn, &goal("t", "first", &[], &[], &[])).unwrap(),
            1
        );
        assert_eq!(
            write_goal(&conn, &goal("t", "second", &[], &[], &[])).unwrap(),
            2
        );
        // Going back to the earlier text is still a new revision, never a rewind.
        assert_eq!(
            write_goal(&conn, &goal("t", "first", &[], &[], &[])).unwrap(),
            3
        );
    }

    #[test]
    fn clearing_requirements_is_a_revision() {
        let conn = conn();
        assert_eq!(
            write_goal(&conn, &goal("t", "ship", &["tests"], &[], &[])).unwrap(),
            1
        );
        assert_eq!(write_goal(&conn, &goal("t", "", &[], &[], &[])).unwrap(), 2);
    }

    #[test]
    fn side_notes_only_row_starts_at_zero() {
        let conn = conn();
        assert_eq!(
            write_goal(&conn, &goal("t", "", &[], &[], &["note"])).unwrap(),
            0
        );
        assert_eq!(
            write_goal(&conn, &goal("t", "", &[], &[], &["note", "more"])).unwrap(),
            0
        );
        assert_eq!(
            write_goal(&conn, &goal("t", "ship", &[], &[], &["note"])).unwrap(),
            1
        );
    }

    #[test]
    fn corrupt_requirements_cannot_be_mistaken_for_an_empty_checklist() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"CREATE TABLE harness_thread_goals (
                 thread_id TEXT PRIMARY KEY,
                 goal TEXT NOT NULL,
                 definition_of_done TEXT NOT NULL,
                 constraints TEXT NOT NULL,
                 side_notes TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
               );
               INSERT INTO harness_thread_goals VALUES ('legacy', 'g', 'not json', '[]', '[]', 1);"#,
        )
        .unwrap();

        ensure_goal_schema(&conn).unwrap();

        assert!(read_goal_snapshot(&conn, "legacy").is_err());
    }

    #[test]
    fn revisions_are_per_thread() {
        let conn = conn();
        assert_eq!(
            write_goal(&conn, &goal("a", "one", &[], &[], &[])).unwrap(),
            1
        );
        assert_eq!(
            write_goal(&conn, &goal("b", "two", &[], &[], &[])).unwrap(),
            1
        );
        assert_eq!(
            write_goal(&conn, &goal("a", "one more", &[], &[], &[])).unwrap(),
            2
        );
        assert_eq!(revision(&conn, "b"), 1);
    }

    #[test]
    fn matching_revision_runs_the_closure() {
        let mut conn = conn();
        assert_eq!(set(&conn, goal("t", "ship", &[], &[], &[])), 1);
        assert_eq!(
            with_current_requirements_conn(&mut conn, "t", 1, || "accepted").unwrap(),
            Some("accepted")
        );
    }

    #[test]
    fn stale_revision_skips_the_closure() {
        let mut conn = conn();
        assert_eq!(set(&conn, goal("t", "ship", &[], &[], &[])), 1);
        let ran = Cell::new(false);
        let out = with_current_requirements_conn(&mut conn, "t", 0, || {
            ran.set(true);
            "accepted"
        })
        .unwrap();
        assert_eq!(out, None);
        assert!(!ran.get());
    }

    #[test]
    fn edit_then_revert_keeps_the_revision_moving() {
        let mut conn = conn();
        assert_eq!(set(&conn, goal("t", "first", &[], &[], &[])), 1);
        assert_eq!(set(&conn, goal("t", "second", &[], &[], &[])), 2);
        assert_eq!(set(&conn, goal("t", "first", &[], &[], &[])), 3);
        // The text looks like revision 1 again, but the revision never rewinds.
        assert_eq!(
            with_current_requirements_conn(&mut conn, "t", 1, || "stale").unwrap(),
            None
        );
        assert_eq!(
            with_current_requirements_conn(&mut conn, "t", 3, || "current").unwrap(),
            Some("current")
        );
    }

    #[test]
    fn side_notes_do_not_stale_arbitration() {
        let mut conn = conn();
        assert_eq!(set(&conn, goal("t", "ship", &[], &[], &[])), 1);
        assert_eq!(set(&conn, goal("t", "ship", &[], &[], &["note"])), 1);
        assert_eq!(
            with_current_requirements_conn(&mut conn, "t", 1, || "ok").unwrap(),
            Some("ok")
        );
    }

    #[test]
    fn missing_thread_arbitrates_at_zero_without_writing() {
        let mut conn = conn();
        assert_eq!(
            with_current_requirements_conn(&mut conn, "none", 0, || "ok").unwrap(),
            Some("ok")
        );
        assert_eq!(
            with_current_requirements_conn(&mut conn, "none", 1, || "no").unwrap(),
            None
        );
        // The rolled-back transaction never created a row.
        assert!(read_goal_snapshot(&conn, "none").unwrap().0.is_none());
    }

    #[test]
    fn arbitration_releases_the_transaction() {
        let mut conn = conn();
        assert_eq!(
            with_current_requirements_conn(&mut conn, "t", 0, || ()).unwrap(),
            Some(())
        );
        // The write lock is gone, so an ordinary write still succeeds.
        assert_eq!(set(&conn, goal("t", "ship", &[], &[], &[])), 1);
    }

    #[test]
    fn errors_fail_closed_without_running_the_closure() {
        let mut bare = Connection::open_in_memory().unwrap();
        let ran = Cell::new(false);
        let out = with_current_requirements_conn(&mut bare, "t", 0, || ran.set(true));
        assert!(out.is_err());
        assert!(!ran.get());
    }

    #[test]
    fn current_objective_numbers_the_definition_of_done_and_cites_once() {
        let goal = goal(
            "t",
            "ship the parser fix",
            &["parser fix", "tests pass"],
            &["no network"],
            &["note one"],
        );
        let section = render_current_objective(&goal, "edit — smallest change", None);
        assert!(section.starts_with("## Current objective\nship the parser fix"));
        assert!(section.contains("1. parser fix"));
        assert!(section.contains("2. tests pass"));
        assert!(section.contains("Constraints: no network"));
        assert!(section.contains("Phase: edit — smallest change"));
        assert_eq!(section.matches("[call:<id>]").count(), 1);
        assert!(section.ends_with(OBJECTIVE_CITATION_LINE));
        assert!(section.chars().count() <= CURRENT_OBJECTIVE_MAX_CHARS);
    }

    #[test]
    fn current_objective_cap_holds_for_huge_inputs_and_keeps_the_citation() {
        let done: Vec<String> = (0..50)
            .map(|index| format!("item {index} ").repeat(40))
            .collect();
        let goal = ThreadGoal {
            thread_id: "t".to_string(),
            goal: "objectiveneedsattention ".repeat(200),
            definition_of_done: done,
            constraints: vec!["c".repeat(2_000)],
            side_notes: vec!["n".repeat(2_000)],
            updated_at_ms: 1,
        };
        let notes = format!("Updated requirement (r1): {}", "x".repeat(5_000));
        let section = render_current_objective(&goal, &"p".repeat(5_000), Some(&notes));
        assert!(
            section.chars().count() <= CURRENT_OBJECTIVE_MAX_CHARS,
            "section grew to {} chars",
            section.chars().count()
        );
        assert!(section.ends_with(OBJECTIVE_CITATION_LINE));
        assert_eq!(section.matches("## Current objective").count(), 1);
    }

    #[test]
    fn current_objective_is_empty_without_requirements_or_notes() {
        let empty = goal("t", "", &[], &[], &[]);
        assert!(render_current_objective(&empty, "edit", None).is_empty());
        assert!(render_current_objective(&empty, "edit", Some("  \n ")).is_empty());
        // A requirement note alone still renders for an otherwise empty goal.
        let noted = render_current_objective(&empty, "edit", Some("Updated requirement (r0): x"));
        assert!(noted.contains("Updated requirement (r0): x"));
    }

    #[test]
    fn steer_correction_heuristics_match_the_documented_cues() {
        for steer in [
            "use the token bucket instead of the lock",
            "actually, keep the old parser",
            "don't touch the retry loop",
            "do not send events from the worker",
            "use rg_search not grep_search",
            "please also update the docs and the changelog entry and the README for the new flag",
        ] {
            assert!(steer_implies_objective_correction(steer), "{steer}");
        }
        for steer in ["", "   ", "continue", "what is the status?", "sounds good"] {
            assert!(!steer_implies_objective_correction(steer), "{steer}");
        }
    }

    #[test]
    fn steer_summary_collapses_whitespace_and_caps_by_chars() {
        let steer = format!("first line\nsecond\t line  {}\n", "é".repeat(300));
        let summary = summarize_steer(&steer, 160);
        assert!(summary.starts_with("first line second line é"));
        assert!(!summary.contains('\n'));
        assert!(summary.chars().count() <= 160);
        assert!(summarize_steer("  padded  ", 160) == "padded");
    }
}
