//! Handoff packages between Aleph crew members and goals.
//!
//! A handoff is the structured "here is what I did and what you need to do
//! next" note attached to a crew goal: summary, files touched, next steps,
//! open questions, optional context, plus the branch and git revision the
//! sender left the work at. It travels through explicit statuses
//! (`pending -> accepted -> completed`, or `declined`) so the receiver's
//! acknowledgement is recorded rather than assumed.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::crews::{ensure_schema, truncate_bytes};
use crate::router::normalize_resource;

pub const HANDOFF_STATUSES: &[&str] = &["pending", "accepted", "completed", "declined"];
pub const MAX_HANDOFF_LIST: usize = 200;
pub const DEFAULT_HANDOFF_LIST: usize = 50;
pub const MAX_HANDOFF_SUMMARY_BYTES: usize = 8 * 1024;
pub const MAX_HANDOFF_CONTEXT_BYTES: usize = 32 * 1024;
pub const MAX_HANDOFF_ITEMS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Handoff {
    pub id: String,
    pub goal_id: String,
    pub dir: String,
    pub from_bot_id: Option<String>,
    pub to_bot_id: String,
    pub summary: String,
    pub files: Vec<String>,
    pub next_steps: Vec<String>,
    pub open_questions: Vec<String>,
    pub context: Option<String>,
    pub branch: Option<String>,
    pub revision: Option<String>,
    pub status: String,
    pub note: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub accepted_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct HandoffInput {
    pub goal_id: String,
    pub dir: String,
    pub from_bot_id: Option<String>,
    pub to_bot_id: String,
    pub summary: String,
    pub files: Vec<String>,
    pub next_steps: Vec<String>,
    pub open_questions: Vec<String>,
    pub context: Option<String>,
    pub branch: Option<String>,
    pub revision: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct HandoffFilter {
    pub goal_id: Option<String>,
    pub dir: Option<String>,
    pub to_bot_id: Option<String>,
    pub from_bot_id: Option<String>,
    pub status: Option<String>,
    pub limit: Option<usize>,
}

const HANDOFF_COLUMNS: &str = "id, goal_id, dir, from_bot_id, to_bot_id, summary, \
    files_json, next_steps_json, open_questions_json, context, branch, revision, \
    status, note, created_at_ms, updated_at_ms, accepted_at_ms";

fn row_to_handoff(row: &Row<'_>) -> rusqlite::Result<Handoff> {
    let files: String = row.get(6)?;
    let next_steps: String = row.get(7)?;
    let open_questions: String = row.get(8)?;
    Ok(Handoff {
        id: row.get(0)?,
        goal_id: row.get(1)?,
        dir: row.get(2)?,
        from_bot_id: row.get(3)?,
        to_bot_id: row.get(4)?,
        summary: row.get(5)?,
        files: serde_json::from_str(&files).unwrap_or_default(),
        next_steps: serde_json::from_str(&next_steps).unwrap_or_default(),
        open_questions: serde_json::from_str(&open_questions).unwrap_or_default(),
        context: row.get(9)?,
        branch: row.get(10)?,
        revision: row.get(11)?,
        status: row.get(12)?,
        note: row.get(13)?,
        created_at_ms: row.get(14)?,
        updated_at_ms: row.get(15)?,
        accepted_at_ms: row.get(16)?,
    })
}

fn normalize_items(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .take(MAX_HANDOFF_ITEMS)
        .collect()
}

fn normalize_handoff_status(raw: &str) -> Result<String, String> {
    let status = raw.trim().to_ascii_lowercase();
    if HANDOFF_STATUSES.contains(&status.as_str()) {
        Ok(status)
    } else {
        Err(format!(
            "Unknown handoff status '{}'. Expected one of: {}",
            raw,
            HANDOFF_STATUSES.join(", ")
        ))
    }
}

fn handoff_transition_allowed(from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        ("pending", "accepted" | "declined") | ("accepted", "completed" | "declined")
    )
}

pub fn create_handoff_conn(
    conn: &Connection,
    input: &HandoffInput,
    now: i64,
) -> Result<Handoff, String> {
    ensure_schema(conn)?;
    let goal_id = input.goal_id.trim();
    if goal_id.is_empty() {
        return Err("Handoff requires a goal_id".to_string());
    }
    let goal_exists: Option<String> = conn
        .query_row(
            "SELECT id FROM haru_aleph_goals WHERE id = ?1",
            params![goal_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if goal_exists.is_none() {
        return Err(format!("Goal '{}' was not found", goal_id));
    }
    let to_bot_id = input.to_bot_id.trim();
    if to_bot_id.is_empty() {
        return Err("Handoff requires a to_bot_id".to_string());
    }
    let summary = input.summary.trim();
    if summary.is_empty() {
        return Err("Handoff summary must not be empty".to_string());
    }
    if summary.len() > MAX_HANDOFF_SUMMARY_BYTES {
        return Err(format!(
            "Handoff summary is too large ({} bytes; max {})",
            summary.len(),
            MAX_HANDOFF_SUMMARY_BYTES
        ));
    }
    let context = input
        .context
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| truncate_bytes(c, MAX_HANDOFF_CONTEXT_BYTES));
    let id = format!("handoff-{}", uuid::Uuid::new_v4());
    let from_bot_id = input
        .from_bot_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    conn.execute(
        "INSERT INTO haru_aleph_handoffs
           (id, goal_id, dir, from_bot_id, to_bot_id, summary, files_json,
            next_steps_json, open_questions_json, context, branch, revision,
            status, note, created_at_ms, updated_at_ms, accepted_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'pending', NULL, ?13, ?13, NULL)",
        params![
            &id,
            goal_id,
            &input.dir,
            from_bot_id,
            to_bot_id,
            summary,
            serde_json::to_string(&normalize_items(&input.files)).unwrap_or_else(|_| "[]".to_string()),
            serde_json::to_string(&normalize_items(&input.next_steps))
                .unwrap_or_else(|_| "[]".to_string()),
            serde_json::to_string(&normalize_items(&input.open_questions))
                .unwrap_or_else(|_| "[]".to_string()),
            &context,
            &input.branch,
            &input.revision,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    get_handoff_conn(conn, &id)?.ok_or_else(|| "handoff was not persisted".to_string())
}

pub fn get_handoff_conn(conn: &Connection, id: &str) -> Result<Option<Handoff>, String> {
    ensure_schema(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {HANDOFF_COLUMNS} FROM haru_aleph_handoffs WHERE id = ?1"
        ))
        .map_err(|e| e.to_string())?;
    stmt.query_row(params![id], row_to_handoff)
        .optional()
        .map_err(|e| e.to_string())
}

pub fn list_handoffs_conn(
    conn: &Connection,
    filter: &HandoffFilter,
) -> Result<Vec<Handoff>, String> {
    ensure_schema(conn)?;
    let limit = filter
        .limit
        .unwrap_or(DEFAULT_HANDOFF_LIST)
        .clamp(1, MAX_HANDOFF_LIST);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {HANDOFF_COLUMNS} FROM haru_aleph_handoffs ORDER BY created_at_ms DESC, rowid DESC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_handoff)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let dir_norm = filter.dir.as_deref().map(normalize_resource);
    let mut out = Vec::new();
    for handoff in rows {
        if let Some(goal_id) = &filter.goal_id {
            if &handoff.goal_id != goal_id {
                continue;
            }
        }
        if let Some(dir) = &dir_norm {
            if normalize_resource(&handoff.dir) != *dir {
                continue;
            }
        }
        if let Some(to) = &filter.to_bot_id {
            if &handoff.to_bot_id != to {
                continue;
            }
        }
        if let Some(from) = &filter.from_bot_id {
            if handoff.from_bot_id.as_deref() != Some(from.as_str()) {
                continue;
            }
        }
        if let Some(status) = &filter.status {
            if &handoff.status != status {
                continue;
            }
        }
        out.push(handoff);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

pub fn update_handoff_conn(
    conn: &Connection,
    id: &str,
    status: &str,
    note: Option<&str>,
    now: i64,
) -> Result<Handoff, String> {
    ensure_schema(conn)?;
    let id = id.trim();
    let current =
        get_handoff_conn(conn, id)?.ok_or_else(|| format!("Handoff '{}' was not found", id))?;
    let target = normalize_handoff_status(status)?;
    if !handoff_transition_allowed(&current.status, &target) {
        return Err(format!(
            "Handoff '{}' cannot move from '{}' to '{}'",
            id, current.status, target
        ));
    }
    let accepted_at = if target == "accepted" && current.accepted_at_ms.is_none() {
        Some(now)
    } else {
        current.accepted_at_ms
    };
    let note_value = note
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or(current.note);
    conn.execute(
        "UPDATE haru_aleph_handoffs
            SET status = ?2, note = ?3, updated_at_ms = ?4, accepted_at_ms = ?5
          WHERE id = ?1",
        params![id, &target, &note_value, now, accepted_at],
    )
    .map_err(|e| e.to_string())?;
    get_handoff_conn(conn, id)?.ok_or_else(|| format!("Handoff '{}' was not found", id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::crews::{create_goal_conn, ensure_schema, GoalCreate};

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_schema(&conn).expect("schema");
        conn
    }

    fn goal(conn: &Connection) -> String {
        create_goal_conn(
            conn,
            &GoalCreate {
                goal: "work".to_string(),
                dir: "c:/proj".to_string(),
                ..Default::default()
            },
            100,
        )
        .unwrap()
        .id
    }

    fn input(goal_id: &str) -> HandoffInput {
        HandoffInput {
            goal_id: goal_id.to_string(),
            dir: "c:/proj".to_string(),
            from_bot_id: Some("nova".to_string()),
            to_bot_id: "ember".to_string(),
            summary: "finished step one".to_string(),
            files: vec!["src/a.rs".to_string()],
            next_steps: vec!["write tests".to_string()],
            open_questions: vec![],
            context: None,
            branch: None,
            revision: None,
        }
    }

    #[test]
    fn a_handoff_requires_an_existing_goal_and_recipient() {
        let conn = test_conn();
        assert!(create_handoff_conn(&conn, &input("goal-missing"), 200)
            .unwrap_err()
            .contains("was not found"));
        let id = goal(&conn);
        let mut bad = input(&id);
        bad.to_bot_id = "   ".to_string();
        assert!(create_handoff_conn(&conn, &bad, 200).is_err());
    }

    #[test]
    fn handoffs_can_be_filtered_by_recipient_and_status() {
        let conn = test_conn();
        let goal_id = goal(&conn);
        let first = create_handoff_conn(&conn, &input(&goal_id), 200).unwrap();
        let mut second_input = input(&goal_id);
        second_input.to_bot_id = "kitsu".to_string();
        create_handoff_conn(&conn, &second_input, 201).unwrap();
        update_handoff_conn(&conn, &first.id, "accepted", None, 202).unwrap();

        let to_ember = list_handoffs_conn(
            &conn,
            &HandoffFilter {
                to_bot_id: Some("ember".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(to_ember.len(), 1);
        assert_eq!(to_ember[0].status, "accepted");

        let pending = list_handoffs_conn(
            &conn,
            &HandoffFilter {
                goal_id: Some(goal_id),
                status: Some("pending".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].to_bot_id, "kitsu");
    }

    #[test]
    fn a_declined_handoff_is_terminal() {
        let conn = test_conn();
        let goal_id = goal(&conn);
        let handoff = create_handoff_conn(&conn, &input(&goal_id), 200).unwrap();
        update_handoff_conn(&conn, &handoff.id, "declined", Some("wrong owner"), 201).unwrap();
        let err = update_handoff_conn(&conn, &handoff.id, "accepted", None, 202).unwrap_err();
        assert!(err.contains("cannot move"), "{err}");
    }
}
