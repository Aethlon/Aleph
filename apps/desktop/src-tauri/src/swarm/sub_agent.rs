//! Sub-agent task model with durable SQLite persistence and memory commit.
//!
//! Tasks are persisted to the unified project DB (`sub_agent_tasks`), so runs
//! survive restarts and results are queryable by the UI. On completion the
//! runner calls `commit_to_memory` to write episodic + knowledge + decision
//! records — this is the "build context → update memory" loop.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use super::context::SubAgentContextBundle;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubAgentFinding {
    pub finding_type: String,
    pub description: String,
    pub file: Option<String>,
    pub details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubAgentResult {
    pub success: bool,
    pub output: String,
    pub summary: String,
    pub findings: Vec<SubAgentFinding>,
    pub modified_files: Vec<String>,
    pub turns_used: u64,
    pub time_ms: u64,
    pub tokens_used: u64,
    pub error: Option<String>,
}

impl SubAgentResult {
    /// Terminal result for a run that stopped at a cancellation checkpoint.
    ///
    /// Carries the partial work collected so far: the parent still needs to know
    /// which files the child touched before it stopped, and a cancelled task row
    /// must not look like a no-op. `error` is the stable lowercase sentinel the
    /// scheduler and the UI key off for cancellation.
    pub fn cancelled(
        turns_used: u64,
        time_ms: u64,
        tokens_used: u64,
        findings: Vec<SubAgentFinding>,
        modified_files: Vec<String>,
    ) -> Self {
        let summary = format!(
            "Cancelled after {} turn(s); {} file(s) modified",
            turns_used,
            modified_files.len()
        );
        Self {
            success: false,
            output: String::new(),
            summary,
            findings,
            modified_files,
            turns_used,
            time_ms,
            tokens_used,
            error: Some(CANCEL_ERROR.to_string()),
        }
    }

    /// Terminal result for a run that outlived its wall-clock budget.
    ///
    /// The timeout reason is preserved verbatim in `error` because the parent
    /// and the UI both report it, and the partial work is kept so a timeout is
    /// not indistinguishable from a crash.
    #[allow(clippy::too_many_arguments)]
    pub fn timed_out(
        timeout_ms: u64,
        turns_used: u64,
        time_ms: u64,
        tokens_used: u64,
        findings: Vec<SubAgentFinding>,
        modified_files: Vec<String>,
    ) -> Self {
        Self {
            success: false,
            output: String::new(),
            summary: format!(
                "Timed out after {}ms after {} turn(s); {} file(s) modified",
                timeout_ms,
                turns_used,
                modified_files.len()
            ),
            findings,
            modified_files,
            turns_used,
            time_ms,
            tokens_used,
            error: Some(format!("Timed out after {}ms", timeout_ms)),
        }
    }
}

/// Stable error sentinel for a cancelled run, persisted on the task row.
pub const CANCEL_ERROR: &str = "cancelled";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SubAgentStatus {
    Pending,
    Running,
    Completed { summary: String },
    Failed { error: String },
}

impl SubAgentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubAgentStatus::Pending => "Pending",
            SubAgentStatus::Running => "Running",
            SubAgentStatus::Completed { .. } => "Completed",
            SubAgentStatus::Failed { .. } => "Failed",
        }
    }

    pub fn from_str(s: &str, payload: Option<&str>) -> Self {
        match s {
            "Running" => SubAgentStatus::Running,
            "Completed" => SubAgentStatus::Completed {
                summary: payload.unwrap_or_default().to_string(),
            },
            "Failed" => SubAgentStatus::Failed {
                error: payload.unwrap_or_default().to_string(),
            },
            _ => SubAgentStatus::Pending,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubAgentTask {
    pub sub_agent_id: String,
    pub parent_session_id: String,
    pub goal_description: String,
    pub kind: String,
    pub status: SubAgentStatus,
    pub context_bundle: Option<SubAgentContextBundle>,
    pub target_files: Vec<String>,
    pub result: Option<SubAgentResult>,
    pub turns_used: u64,
    pub max_turns: u64,
    /// Delegation depth: 0 for a task spawned by the parent session, +1 for each
    /// sub-agent that spawns another. Enforced by the runner against
    /// `MAX_SUB_AGENT_DEPTH`; defaulted so pre-depth rows deserialize as 0.
    #[serde(default)]
    pub depth: u32,
    pub created_at_ms: u64,
    pub completed_at_ms: Option<u64>,
}

impl SubAgentTask {
    pub fn new(parent_session_id: &str, goal: &str, kind: &str) -> Self {
        Self {
            sub_agent_id: format!("sub-agent-{}", uuid::Uuid::new_v4()),
            parent_session_id: parent_session_id.to_string(),
            goal_description: goal.to_string(),
            kind: kind.to_string(),
            status: SubAgentStatus::Pending,
            context_bundle: None,
            target_files: Vec::new(),
            result: None,
            turns_used: 0,
            max_turns: 20,
            depth: 0,
            created_at_ms: chrono::Utc::now().timestamp_millis() as u64,
            completed_at_ms: None,
        }
    }

    /// Record a terminal outcome on the row.
    ///
    /// Every exit path (success, failure, cancellation, timeout, abort) settles
    /// through here so the durable shape is identical: `status`, `result` and a
    /// `completed_at_ms`. A cancelled run persists `Failed { error: "cancelled" }`
    /// and keeps its partial result rather than leaving a `Running` row behind.
    pub fn settle(&mut self, result: SubAgentResult) {
        self.status = if result.success {
            SubAgentStatus::Completed {
                summary: result.summary.clone(),
            }
        } else {
            SubAgentStatus::Failed {
                error: result.error.clone().unwrap_or_else(|| "failed".to_string()),
            }
        };
        self.result = Some(result);
        self.completed_at_ms = Some(chrono::Utc::now().timestamp_millis() as u64);
    }

    /// True while the row still needs a terminal write.
    pub fn is_unsettled(&self) -> bool {
        matches!(
            self.status,
            SubAgentStatus::Pending | SubAgentStatus::Running
        )
    }
}

// ─── Persistence ─────────────────────────────────────────────────────────────

pub fn persist_task(app_handle: &AppHandle, dir: &str, task: &SubAgentTask) -> Result<(), String> {
    let conn = crate::db::get_db_connection(app_handle, dir)?;
    let status = task.status.as_str();
    let status_payload = match &task.status {
        SubAgentStatus::Completed { summary } => Some(summary.clone()),
        SubAgentStatus::Failed { error } => Some(error.clone()),
        _ => None,
    };
    let context_json = task
        .context_bundle
        .as_ref()
        .map(|c| serde_json::to_string(c).unwrap_or_default());
    let result_json = task
        .result
        .as_ref()
        .map(|r| serde_json::to_string(r).unwrap_or_default());
    let target_files =
        serde_json::to_string(&task.target_files).unwrap_or_else(|_| "[]".to_string());

    conn.execute(
        "INSERT INTO sub_agent_tasks
            (sub_agent_id, parent_session_id, goal_description, kind, status, context_bundle_json,
             target_files, result_json, error, turns_used, max_turns, depth, created_at_ms, completed_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(sub_agent_id) DO UPDATE SET
            status = excluded.status,
            context_bundle_json = excluded.context_bundle_json,
            target_files = excluded.target_files,
            result_json = excluded.result_json,
            error = excluded.error,
            turns_used = excluded.turns_used,
            max_turns = excluded.max_turns,
            depth = excluded.depth,
            completed_at_ms = excluded.completed_at_ms",
        params![
            task.sub_agent_id,
            task.parent_session_id,
            task.goal_description,
            task.kind,
            status,
            context_json,
            target_files,
            result_json,
            status_payload,
            task.turns_used as i64,
            task.max_turns as i64,
            task.depth as i64,
            task.created_at_ms as i64,
            task.completed_at_ms.map(|v| v as i64),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_task(
    app_handle: &AppHandle,
    dir: &str,
    sub_agent_id: &str,
) -> Result<Option<SubAgentTask>, String> {
    let conn = crate::db::get_db_connection(app_handle, dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT sub_agent_id, parent_session_id, goal_description, kind, status, context_bundle_json,
                    target_files, result_json, error, turns_used, max_turns, depth, created_at_ms, completed_at_ms
             FROM sub_agent_tasks WHERE sub_agent_id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![sub_agent_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)?,
                row.get::<_, Option<i64>>(13)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    if let Some(row) = rows.next() {
        let (
            id,
            parent,
            goal,
            kind,
            status_str,
            context_json,
            target_files_json,
            result_json,
            error,
            turns,
            max_turns,
            depth,
            created,
            completed,
        ) = row.map_err(|e| e.to_string())?;

        let status = SubAgentStatus::from_str(&status_str, error.as_deref());
        let context_bundle =
            context_json.and_then(|c| serde_json::from_str::<SubAgentContextBundle>(&c).ok());
        let target_files: Vec<String> =
            serde_json::from_str(&target_files_json).unwrap_or_default();
        let result = result_json.and_then(|r| serde_json::from_str::<SubAgentResult>(&r).ok());

        Ok(Some(SubAgentTask {
            sub_agent_id: id,
            parent_session_id: parent,
            goal_description: goal,
            kind,
            status,
            context_bundle,
            target_files,
            result,
            turns_used: turns as u64,
            max_turns: max_turns as u64,
            depth: depth.max(0) as u32,
            created_at_ms: created as u64,
            completed_at_ms: completed.map(|v| v as u64),
        }))
    } else {
        Ok(None)
    }
}

pub fn list_tasks(
    app_handle: &AppHandle,
    dir: &str,
    parent_session_id: Option<&str>,
) -> Result<Vec<SubAgentTask>, String> {
    let conn = crate::db::get_db_connection(app_handle, dir)?;
    let ids: Vec<String> = match parent_session_id {
        Some(session) => {
            let mut stmt = conn
                .prepare(
                    "SELECT sub_agent_id FROM sub_agent_tasks WHERE parent_session_id = ?1 ORDER BY created_at_ms DESC LIMIT 100",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![session], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.filter_map(|r| r.ok()).collect()
        }
        None => {
            let mut stmt = conn
                .prepare("SELECT sub_agent_id FROM sub_agent_tasks ORDER BY created_at_ms DESC LIMIT 200")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.filter_map(|r| r.ok()).collect()
        }
    };

    let mut out = Vec::new();
    for id in ids {
        if let Some(task) = load_task(app_handle, dir, &id)? {
            out.push(task);
        }
    }
    Ok(out)
}

// ─── Memory commit (the "build context → update memory" contract) ───────────

pub async fn commit_to_memory(
    app_handle: &AppHandle,
    dir: &str,
    task: &SubAgentTask,
    result: &SubAgentResult,
) -> Result<(), String> {
    // 1. Episodic record.
    let _ = crate::memory::execution::record_execution(
        app_handle.clone(),
        dir.to_string(),
        task.parent_session_id.clone(),
        format!("sub_agent:{}", task.kind),
        result.time_ms as i64,
        result.success,
        result.error.clone(),
        Some(truncate(&task.goal_description, 300)),
    )
    .await;

    // 2. Knowledge facts from findings.
    for (i, f) in result.findings.iter().enumerate() {
        let key = format!(
            "subagent/{}/{}",
            task.kind,
            slugify(&f.description).unwrap_or_else(|| format!("finding-{}", i))
        );
        let mut value = f.description.clone();
        if let Some(d) = &f.details {
            value.push_str(&format!("\nDetails: {}", d));
        }
        let related = f.file.clone().unwrap_or_default();
        let _ = crate::memory::knowledge::store_knowledge_fact(
            app_handle.clone(),
            dir.to_string(),
            key,
            value,
            Some(0.8),
            Some(format!("sub_agent:{}", task.kind)),
            if related.is_empty() {
                None
            } else {
                Some(related)
            },
        )
        .await;
    }

    // 3. Decision record when the task succeeded.
    if result.success && !result.summary.is_empty() {
        let _ = crate::memory::decision::store_decision(
            app_handle.clone(),
            dir.to_string(),
            truncate(&task.goal_description, 400),
            truncate(&result.summary, 600),
            None,
            Some(truncate(&result.output, 800)),
            Some(0.7),
            Some(result.modified_files.join(", ").chars().take(300).collect()),
            Some(task.parent_session_id.clone()),
        )
        .await;
    }

    // 4. Execution records per modified file (cheap, useful for impact maps).
    for path in &result.modified_files {
        let conn = crate::memory::schema::get_memory_db_connection(app_handle, dir)?;
        let _ = crate::memory::episodic_memory::EpisodicMemoryEngine::record_co_occurrence(
            &conn,
            &task.goal_description,
            path,
        );
    }

    Ok(())
}

fn slugify(s: &str) -> Option<String> {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed: String = cleaned.chars().take(60).collect();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}...", &s[..max])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_normalizes() {
        assert_eq!(slugify("Fix Login Flow").as_deref(), Some("fix_login_flow"));
        assert_eq!(slugify("a b").as_deref(), Some("a_b"));
        assert_eq!(slugify("###").as_deref(), Some("___"));
    }

    #[test]
    fn status_roundtrip() {
        let s = SubAgentStatus::from_str("Completed", Some("done!"));
        assert!(matches!(s, SubAgentStatus::Completed { ref summary } if summary == "done!"));
        assert_eq!(s.as_str(), "Completed");

        let f = SubAgentStatus::from_str("Failed", Some("boom"));
        assert!(matches!(f, SubAgentStatus::Failed { ref error } if error == "boom"));
        assert_eq!(f.as_str(), "Failed");

        assert_eq!(
            SubAgentStatus::from_str("Unknown", None),
            SubAgentStatus::Pending
        );
    }

    #[test]
    fn new_task_defaults() {
        let t = SubAgentTask::new("sess-1", "do the thing", "edit");
        assert_eq!(t.kind, "edit");
        assert_eq!(t.max_turns, 20);
        assert_eq!(t.depth, 0);
        assert!(t.sub_agent_id.starts_with("sub-agent-"));
        assert!(matches!(t.status, SubAgentStatus::Pending));
    }

    /// A cancelled run must leave the same terminal shape as any other failure:
    /// Failed{error:"cancelled"}, a completed timestamp, and the partial result
    /// (findings + modified files + a non-empty summary) preserved.
    #[test]
    fn cancelled_settlement_is_terminal_and_keeps_partial_work() {
        let mut task = SubAgentTask::new("sess-1", "refactor", "edit");
        task.status = SubAgentStatus::Running;
        task.turns_used = 3;

        let result = SubAgentResult::cancelled(
            3,
            1_200,
            42,
            vec![SubAgentFinding {
                finding_type: "finding".to_string(),
                description: "found the entry point".to_string(),
                file: Some("src/main.rs".to_string()),
                details: None,
            }],
            vec!["src/main.rs".to_string()],
        );
        assert_eq!(result.error.as_deref(), Some(CANCEL_ERROR));
        assert!(!result.summary.is_empty());
        assert_eq!(result.modified_files, vec!["src/main.rs".to_string()]);

        task.settle(result.clone());

        assert!(!task.is_unsettled());
        assert!(matches!(
            &task.status,
            SubAgentStatus::Failed { error } if error == CANCEL_ERROR
        ));
        assert!(task.completed_at_ms.is_some());
        let persisted = task.result.expect("result must be persisted on cancel");
        assert_eq!(persisted.turns_used, 3);
        assert_eq!(persisted.modified_files, result.modified_files);
        assert_eq!(persisted.findings.len(), 1);
    }

    /// An automatic timeout is a terminal, persisted outcome with the timeout
    /// reason in `error`, not a row left Running.
    #[test]
    fn timeout_settlement_carries_the_reason() {
        let mut task = SubAgentTask::new("sess-1", "search", "research");
        task.status = SubAgentStatus::Running;
        task.settle(SubAgentResult::timed_out(
            180_000,
            2,
            181_000,
            7,
            Vec::new(),
            Vec::new(),
        ));

        assert!(!task.is_unsettled());
        assert!(matches!(
            &task.status,
            SubAgentStatus::Failed { error } if error.contains("Timed out after 180000ms")
        ));
        assert!(task.completed_at_ms.is_some());
        assert!(task
            .result
            .as_ref()
            .and_then(|r| r.error.as_deref())
            .is_some_and(|e| e.contains("Timed out")));
    }

    /// Rows written before `depth` existed deserialize as depth 0 rather than
    /// failing, so a legacy task row is still readable.
    #[test]
    fn legacy_task_json_defaults_depth() {
        let json = serde_json::json!({
            "sub_agent_id": "sub-agent-legacy",
            "parent_session_id": "sess-1",
            "goal_description": "old row",
            "kind": "edit",
            "status": "Running",
            "context_bundle": null,
            "target_files": [],
            "result": null,
            "turns_used": 0,
            "max_turns": 20,
            "created_at_ms": 1,
            "completed_at_ms": null
        });
        let task: SubAgentTask = serde_json::from_value(json).expect("legacy task deserializes");
        assert_eq!(task.depth, 0);
    }

    #[test]
    fn depth_roundtrips_through_serde() {
        let mut task = SubAgentTask::new("sess-1", "nested", "edit");
        task.depth = 2;
        let json = serde_json::to_value(&task).unwrap();
        assert_eq!(json["depth"], 2);
        let back: SubAgentTask = serde_json::from_value(json).unwrap();
        assert_eq!(back.depth, 2);
    }
}
