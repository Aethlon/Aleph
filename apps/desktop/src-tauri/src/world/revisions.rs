//! Revision-aware test runs for Aleph crew goals.
//!
//! A recorded test run is keyed to the git revision of the checkout it ran in
//! plus a fingerprint of the uncommitted working tree (dirty hash). When either
//! changes — a new commit, a rebase, an uncommitted edit — the run is reported
//! as stale and the command is listed for re-run, so a goal cannot be marked
//! complete against test results produced at a different revision of the code.
//!
//! The runner itself is unchanged: the agent runs the command through
//! `run_command` and reports the result with `crew_test_report`. This module
//! only records and compares.

use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

use super::crews::ensure_schema;

pub const MAX_TEST_COMMAND_LEN: usize = 2_000;
pub const MAX_TEST_RUN_LIST: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TestRun {
    pub id: String,
    pub goal_id: String,
    pub dir: String,
    pub command: String,
    pub passed: bool,
    pub summary: Option<String>,
    pub output: Option<String>,
    /// Git revision the run was recorded against (`""` when unknown).
    pub revision: String,
    /// Working-tree fingerprint at record time (`""` when clean).
    pub dirty_hash: String,
    pub files: Vec<String>,
    pub duration_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct TestRunInput {
    pub goal_id: String,
    pub dir: String,
    pub command: String,
    pub passed: bool,
    pub summary: Option<String>,
    pub output: Option<String>,
    pub revision: String,
    pub dirty_hash: String,
    pub files: Vec<String>,
    pub duration_ms: Option<i64>,
}

/// The freshness verdict for one command's latest run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TestCommandStatus {
    pub command: String,
    pub passed: bool,
    pub revision: String,
    pub dirty_hash: String,
    pub created_at_ms: i64,
    pub fresh: bool,
    pub stale_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TestStatus {
    /// Latest run per command (plus required commands that never ran), newest
    /// first.
    pub latest: Vec<TestCommandStatus>,
    /// Commands whose latest run no longer matches the current revision, and
    /// required commands with no recorded run.
    pub stale_commands: Vec<String>,
    /// Commands that passed at the current revision.
    pub fresh_passing: Vec<String>,
    /// Commands whose latest run failed (regardless of revision).
    pub failing_commands: Vec<String>,
    /// True when every recorded and required command has a fresh passing run.
    /// An empty history is NOT fresh: no tests recorded means nothing was
    /// verified.
    pub all_fresh: bool,
}

/// `stale_reason` for a required command that has never been reported.
pub const REQUIRED_COMMAND_NOT_RUN: &str = "required command has no recorded run";

const TEST_COLUMNS: &str =
    "id, goal_id, dir, command, passed, summary, output, revision, dirty_hash, \
     files_json, duration_ms, created_at_ms";

fn row_to_run(row: &Row<'_>) -> rusqlite::Result<TestRun> {
    let files: String = row.get("files_json")?;
    Ok(TestRun {
        id: row.get(0)?,
        goal_id: row.get(1)?,
        dir: row.get(2)?,
        command: row.get(3)?,
        passed: row.get::<_, i64>(4)? != 0,
        summary: row.get(5)?,
        output: row.get(6)?,
        revision: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
        dirty_hash: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
        files: serde_json::from_str(&files).unwrap_or_default(),
        duration_ms: row.get("duration_ms")?,
        created_at_ms: row.get(11)?,
    })
}

pub fn record_test_run_conn(
    conn: &Connection,
    input: &TestRunInput,
    now: i64,
) -> Result<TestRun, String> {
    ensure_schema(conn)?;
    let command = input.command.trim().to_string();
    if command.is_empty() {
        return Err("Test command must not be empty".to_string());
    }
    if command.len() > MAX_TEST_COMMAND_LEN {
        return Err(format!(
            "Test command is too long ({} bytes; max {})",
            command.len(),
            MAX_TEST_COMMAND_LEN
        ));
    }
    let id = format!("trun-{}", uuid::Uuid::new_v4());
    let files: Vec<String> = input
        .files
        .iter()
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .take(100)
        .collect();
    conn.execute(
        "INSERT INTO haru_aleph_test_runs
           (id, goal_id, dir, command, passed, summary, output, revision, dirty_hash,
            files_json, duration_ms, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            &id,
            &input.goal_id,
            &input.dir,
            &command,
            input.passed as i64,
            &input.summary,
            &input.output,
            &input.revision,
            &input.dirty_hash,
            serde_json::to_string(&files).unwrap_or_else(|_| "[]".to_string()),
            input.duration_ms,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    get_test_run_conn(conn, &id)?.ok_or_else(|| "test run was not persisted".to_string())
}

fn get_test_run_conn(conn: &Connection, id: &str) -> Result<Option<TestRun>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {TEST_COLUMNS} FROM haru_aleph_test_runs WHERE id = ?1"
        ))
        .map_err(|e| e.to_string())?;
    stmt.query_row(params![id], row_to_run)
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
        .map_err(|e| e.to_string())
}

pub fn test_runs_for_goal_conn(conn: &Connection, goal_id: &str) -> Result<Vec<TestRun>, String> {
    ensure_schema(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {TEST_COLUMNS} FROM haru_aleph_test_runs
              WHERE goal_id = ?1 ORDER BY created_at_ms DESC, rowid DESC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![goal_id], row_to_run)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows.into_iter().take(MAX_TEST_RUN_LIST).collect())
}

/// Whether any test run has been recorded for a goal. Cheap existence check so
/// callers that would otherwise fingerprint a checkout with git can skip it.
pub fn has_test_runs_conn(conn: &Connection, goal_id: &str) -> Result<bool, String> {
    ensure_schema(conn)?;
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM haru_aleph_test_runs WHERE goal_id = ?1)",
        params![goal_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|exists| exists != 0)
    .map_err(|e| e.to_string())
}

/// Compare a goal's recorded runs against the current checkout state.
///
/// `current_revision` and `current_dirty_hash` come from
/// [`super::crews::git_state`]; an empty revision means "no git available",
/// in which case only the dirty hash is compared and a clean-tree run stays
/// fresh.
pub fn test_status_conn(
    conn: &Connection,
    goal_id: &str,
    current_revision: &str,
    current_dirty_hash: &str,
) -> Result<TestStatus, String> {
    ensure_schema(conn)?;
    let runs = test_runs_for_goal_conn(conn, goal_id)?;
    let mut latest: Vec<TestCommandStatus> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for run in runs {
        if seen.contains(&run.command) {
            continue;
        }
        seen.push(run.command.clone());
        let stale_reason = if run.revision.is_empty() && run.dirty_hash.is_empty() {
            Some("run was recorded without a revision".to_string())
        } else if !run.revision.is_empty()
            && !current_revision.is_empty()
            && run.revision != current_revision
        {
            Some("revision changed".to_string())
        } else if run.dirty_hash != current_dirty_hash {
            Some("working tree changed".to_string())
        } else {
            None
        };
        latest.push(TestCommandStatus {
            command: run.command.clone(),
            passed: run.passed,
            revision: run.revision.clone(),
            dirty_hash: run.dirty_hash.clone(),
            created_at_ms: run.created_at_ms,
            fresh: stale_reason.is_none(),
            stale_reason,
        });
    }
    // Required commands that never ran are stale, never silently fresh.
    for command in super::crews::required_commands_conn(conn, goal_id)? {
        if seen.contains(&command) {
            continue;
        }
        seen.push(command.clone());
        latest.push(TestCommandStatus {
            command,
            passed: false,
            revision: String::new(),
            dirty_hash: String::new(),
            created_at_ms: 0,
            fresh: false,
            stale_reason: Some(REQUIRED_COMMAND_NOT_RUN.to_string()),
        });
    }
    let stale_commands: Vec<String> = latest
        .iter()
        .filter(|entry| !entry.fresh)
        .map(|entry| entry.command.clone())
        .collect();
    let failing_commands: Vec<String> = latest
        .iter()
        .filter(|entry| {
            !entry.passed && entry.stale_reason.as_deref() != Some(REQUIRED_COMMAND_NOT_RUN)
        })
        .map(|entry| entry.command.clone())
        .collect();
    let fresh_passing: Vec<String> = latest
        .iter()
        .filter(|entry| entry.fresh && entry.passed)
        .map(|entry| entry.command.clone())
        .collect();
    let all_fresh = !latest.is_empty() && latest.iter().all(|entry| entry.fresh && entry.passed);
    Ok(TestStatus {
        latest,
        stale_commands,
        fresh_passing,
        failing_commands,
        all_fresh,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_schema(&conn).expect("schema");
        conn
    }

    fn record(
        conn: &Connection,
        command: &str,
        passed: bool,
        revision: &str,
        dirty: &str,
        now: i64,
    ) {
        record_test_run_conn(
            conn,
            &TestRunInput {
                goal_id: "goal-1".to_string(),
                dir: "c:/proj".to_string(),
                command: command.to_string(),
                passed,
                summary: None,
                output: None,
                revision: revision.to_string(),
                dirty_hash: dirty.to_string(),
                files: vec![],
                duration_ms: None,
            },
            now,
        )
        .unwrap();
    }

    #[test]
    fn only_the_latest_run_per_command_counts() {
        let conn = test_conn();
        record(&conn, "cargo test", false, "r1", "", 100);
        record(&conn, "cargo test", true, "r1", "", 200);
        record(&conn, "npm test", true, "r1", "", 300);
        let status = test_status_conn(&conn, "goal-1", "r1", "").unwrap();
        assert_eq!(status.latest.len(), 2);
        assert_eq!(status.failing_commands, Vec::<String>::new());
        assert!(status.all_fresh);
        // The older failing run of cargo test is superseded.
        assert_eq!(
            status
                .latest
                .iter()
                .find(|e| e.command == "cargo test")
                .unwrap()
                .passed,
            true
        );
    }

    #[test]
    fn a_failed_run_is_never_fresh() {
        let conn = test_conn();
        record(&conn, "cargo test", false, "r1", "", 100);
        let status = test_status_conn(&conn, "goal-1", "r1", "").unwrap();
        assert!(!status.all_fresh);
        assert_eq!(status.failing_commands, vec!["cargo test".to_string()]);
    }

    #[test]
    fn an_unrecorded_history_is_not_fresh() {
        let conn = test_conn();
        let status = test_status_conn(&conn, "goal-none", "r1", "").unwrap();
        assert!(!status.all_fresh);
        assert!(status.latest.is_empty());
    }

    #[test]
    fn required_commands_without_a_run_are_stale_but_not_failing() {
        let conn = test_conn();
        conn.execute(
            "INSERT INTO haru_aleph_goal_required_commands (goal_id, command, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params!["goal-1", "cargo test", 100],
        )
        .unwrap();
        let status = test_status_conn(&conn, "goal-1", "r1", "").unwrap();
        assert_eq!(status.latest.len(), 1);
        assert_eq!(
            status.latest[0].stale_reason.as_deref(),
            Some(REQUIRED_COMMAND_NOT_RUN)
        );
        assert_eq!(status.stale_commands, vec!["cargo test".to_string()]);
        assert!(status.failing_commands.is_empty());
        assert!(!status.all_fresh);

        record(&conn, "cargo test", true, "r1", "", 200);
        let status = test_status_conn(&conn, "goal-1", "r1", "").unwrap();
        assert!(
            status.all_fresh,
            "a fresh passing run satisfies the requirement"
        );
        assert!(status.stale_commands.is_empty());
    }

    #[test]
    fn has_test_runs_reflects_recorded_history() {
        let conn = test_conn();
        assert!(!has_test_runs_conn(&conn, "goal-1").unwrap());
        record(&conn, "cargo test", true, "r1", "", 100);
        assert!(has_test_runs_conn(&conn, "goal-1").unwrap());
        assert!(!has_test_runs_conn(&conn, "goal-2").unwrap());
    }

    #[test]
    fn a_run_without_a_revision_is_flagged() {
        let conn = test_conn();
        record(&conn, "cargo test", true, "", "", 100);
        let status = test_status_conn(&conn, "goal-1", "r1", "").unwrap();
        assert_eq!(
            status.latest[0].stale_reason.as_deref(),
            Some("run was recorded without a revision")
        );
    }
}
