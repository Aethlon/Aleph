//! Durable Hub state for Crew rooms.
//!
//! The pure decisions live in [`super::hub`]; this module stores them: the
//! shared instructions/memory/library, task identity rows (so a replay returns
//! the same cards and a conflicting plan is refused), capacity claiming across
//! hubs, and idempotent recaps.

use rusqlite::{params, Connection, OptionalExtension};

use super::hub::{
    admit_task, recap_message_id, recap_text, settle_hub, HubCapacity, HubContext, HubItemState,
    HubSettlement, HubTaskIdentity, PlanAdmission, RecapMode, StoredHubTask,
};

const ACTIVE_STATES: &str = "('starting', 'working')";
const STALE_STARTING_MS: i64 = 10 * 60_000;

fn state_to_str(state: HubItemState) -> &'static str {
    match state {
        HubItemState::Queued => "queued",
        HubItemState::Starting => "starting",
        HubItemState::Working => "working",
        HubItemState::Waiting => "waiting",
        HubItemState::Completed => "completed",
        HubItemState::Failed => "failed",
        HubItemState::Cancelled => "cancelled",
    }
}

fn state_from_str(raw: &str) -> HubItemState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "starting" => HubItemState::Starting,
        "working" => HubItemState::Working,
        "waiting" => HubItemState::Waiting,
        "completed" => HubItemState::Completed,
        "failed" => HubItemState::Failed,
        "cancelled" => HubItemState::Cancelled,
        _ => HubItemState::Queued,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubTaskRow {
    pub id: String,
    pub room_id: String,
    pub request_id: String,
    pub task_key: String,
    pub fingerprint: String,
    pub title: String,
    pub prompt: String,
    pub state: HubItemState,
    pub worker_thread_id: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub attempts: u32,
    pub nudged_at_ms: Option<i64>,
    pub resends: u32,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl HubTaskRow {
    fn stored(&self) -> StoredHubTask {
        StoredHubTask {
            request_id: self.request_id.clone(),
            task_key: self.task_key.clone(),
            fingerprint: self.fingerprint.clone(),
            thread_id: self.worker_thread_id.clone(),
        }
    }
}

fn row_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<HubTaskRow> {
    let state: String = row.get(7)?;
    Ok(HubTaskRow {
        id: row.get(0)?,
        room_id: row.get(1)?,
        request_id: row.get(2)?,
        task_key: row.get(3)?,
        fingerprint: row.get(4)?,
        title: row.get(5)?,
        prompt: row.get(6)?,
        state: state_from_str(&state),
        worker_thread_id: row.get(8)?,
        result: row.get(9)?,
        error: row.get(10)?,
        attempts: row.get::<_, i64>(11)?.max(0) as u32,
        nudged_at_ms: row.get(12)?,
        resends: row.get::<_, i64>(13)?.max(0) as u32,
        created_at_ms: row.get(14)?,
        updated_at_ms: row.get(15)?,
    })
}

const ROW_COLS: &str = "id, room_id, request_id, task_key, fingerprint, title, prompt, state, \
     worker_thread_id, result, error, attempts, nudged_at_ms, resends, created_at_ms, updated_at_ms";

pub fn ensure_hub_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_hub_context (
            room_id TEXT PRIMARY KEY,
            instructions TEXT NOT NULL DEFAULT '',
            memory_index TEXT NOT NULL DEFAULT '',
            library_dir TEXT,
            updated_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS haru_hub_tasks (
            id TEXT PRIMARY KEY,
            room_id TEXT NOT NULL,
            request_id TEXT NOT NULL,
            task_key TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            title TEXT NOT NULL,
            prompt TEXT NOT NULL,
            state TEXT NOT NULL,
            worker_thread_id TEXT,
            result TEXT,
            error TEXT,
            attempts INTEGER NOT NULL DEFAULT 0,
            nudged_at_ms INTEGER,
            resends INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            UNIQUE(room_id, request_id, task_key)
         );
         CREATE INDEX IF NOT EXISTS idx_hub_tasks_room ON haru_hub_tasks(room_id, state);
         CREATE TABLE IF NOT EXISTS haru_hub_recaps (
            message_id TEXT PRIMARY KEY,
            room_id TEXT NOT NULL,
            request_id TEXT NOT NULL,
            body TEXT NOT NULL,
            delivered_at_ms INTEGER
         );",
    )
    .map_err(|e| format!("hub schema: {e}"))
}

pub fn read_context(conn: &Connection, room_id: &str) -> Result<HubContext, String> {
    ensure_hub_schema(conn)?;
    conn.query_row(
        "SELECT instructions, memory_index, library_dir FROM haru_hub_context WHERE room_id = ?1",
        params![room_id],
        |row| {
            Ok(HubContext {
                instructions: row.get(0)?,
                memory_index: row.get(1)?,
                library_dir: row.get(2)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
    .map(|row| row.unwrap_or_default())
}

pub fn write_context(
    conn: &Connection,
    room_id: &str,
    context: &HubContext,
    now_ms: i64,
) -> Result<(), String> {
    ensure_hub_schema(conn)?;
    conn.execute(
        "INSERT INTO haru_hub_context (room_id, instructions, memory_index, library_dir, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(room_id) DO UPDATE SET
            instructions = excluded.instructions,
            memory_index = excluded.memory_index,
            library_dir = excluded.library_dir,
            updated_at_ms = excluded.updated_at_ms",
        params![
            room_id,
            context.instructions,
            context.memory_index,
            context.library_dir,
            now_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Admit one planned task. New rows are inserted `queued`; a replay returns the
/// stored thread; a conflicting plan under the same key is refused.
pub fn admit_task_in_conn(
    conn: &Connection,
    room_id: &str,
    identity: &HubTaskIdentity,
    title: &str,
    prompt: &str,
    now_ms: i64,
) -> Result<PlanAdmission, String> {
    ensure_hub_schema(conn)?;
    let existing: Option<HubTaskRow> = conn
        .query_row(
            &format!(
                "SELECT {ROW_COLS} FROM haru_hub_tasks
                  WHERE room_id = ?1 AND request_id = ?2 AND task_key = ?3"
            ),
            params![room_id, identity.request_id, identity.task_key],
            row_of,
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let stored = existing.as_ref().map(HubTaskRow::stored);
    let admission = admit_task(stored.as_ref(), identity);
    if matches!(admission, PlanAdmission::New) {
        conn.execute(
            "INSERT INTO haru_hub_tasks
                (id, room_id, request_id, task_key, fingerprint, title, prompt, state,
                 worker_thread_id, result, error, attempts, nudged_at_ms, resends,
                 created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'queued', NULL, NULL, NULL, 0, NULL, 0, ?8, ?8)
             ON CONFLICT(room_id, request_id, task_key) DO NOTHING",
            params![
                format!("hub-task-{}", uuid::Uuid::new_v4()),
                room_id,
                identity.request_id,
                identity.task_key,
                identity.fingerprint,
                title,
                prompt,
                now_ms
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(admission)
}

/// Recover `starting` rows whose dispatch never reported (a crash between
/// claim and start), so they cannot hold capacity forever.
pub fn reconcile_stale_starting_in_conn(conn: &Connection, now_ms: i64) -> Result<usize, String> {
    ensure_hub_schema(conn)?;
    let changed = conn
        .execute(
            "UPDATE haru_hub_tasks
                SET state = 'failed',
                    error = 'interrupted before the worker started',
                    updated_at_ms = ?1
              WHERE state = 'starting' AND updated_at_ms <= ?2",
            params![now_ms, now_ms - STALE_STARTING_MS],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed)
}

/// Claim as many queued tasks as both caps allow, atomically per row.
pub fn claim_capacity_in_conn(
    conn: &Connection,
    room_id: &str,
    hub_limit: u32,
    global_limit: u32,
    now_ms: i64,
) -> Result<Vec<HubTaskRow>, String> {
    ensure_hub_schema(conn)?;
    reconcile_stale_starting_in_conn(conn, now_ms)?;
    let hub_held: u32 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM haru_hub_tasks WHERE room_id = ?1 AND state IN {ACTIVE_STATES}"
            ),
            params![room_id],
            |row| row.get::<_, i64>(0),
        )
        .map_err(|e| e.to_string())? as u32;
    let global_held: u32 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM haru_hub_tasks WHERE state IN {ACTIVE_STATES}"),
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(|e| e.to_string())? as u32;
    let available = HubCapacity {
        hub_limit,
        global_limit,
        hub_held,
        global_held,
    }
    .available();
    if available == 0 {
        return Ok(Vec::new());
    }
    conn.execute(
        "UPDATE haru_hub_tasks
            SET state = 'starting', updated_at_ms = ?1
          WHERE id IN (
              SELECT id FROM haru_hub_tasks
               WHERE room_id = ?2 AND state = 'queued'
               ORDER BY created_at_ms ASC
               LIMIT ?3
          )
          AND state = 'queued'",
        params![now_ms, room_id, available],
    )
    .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ROW_COLS} FROM haru_hub_tasks
              WHERE room_id = ?1 AND state = 'starting'
              ORDER BY created_at_ms ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![room_id], row_of)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

pub fn list_request_in_conn(
    conn: &Connection,
    room_id: &str,
    request_id: &str,
) -> Result<Vec<HubTaskRow>, String> {
    ensure_hub_schema(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ROW_COLS} FROM haru_hub_tasks
              WHERE room_id = ?1 AND request_id = ?2 ORDER BY created_at_ms ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![room_id, request_id], row_of)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

pub fn set_state_in_conn(
    conn: &Connection,
    id: &str,
    state: HubItemState,
    result: Option<&str>,
    error: Option<&str>,
    now_ms: i64,
) -> Result<(), String> {
    ensure_hub_schema(conn)?;
    conn.execute(
        "UPDATE haru_hub_tasks
            SET state = ?1, result = COALESCE(?2, result), error = COALESCE(?3, error),
                updated_at_ms = ?4
          WHERE id = ?5",
        params![state_to_str(state), result, error, now_ms, id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Attach a worker thread and move to `working`.
pub fn attach_worker_in_conn(
    conn: &Connection,
    id: &str,
    thread_id: &str,
    now_ms: i64,
) -> Result<(), String> {
    ensure_hub_schema(conn)?;
    conn.execute(
        "UPDATE haru_hub_tasks
            SET worker_thread_id = ?1, state = 'working', attempts = attempts + 1,
                updated_at_ms = ?2
          WHERE id = ?3",
        params![thread_id, now_ms, id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Record a health action on the row so the ladder does not repeat itself.
pub fn record_health_in_conn(
    conn: &Connection,
    id: &str,
    nudged_at_ms: Option<i64>,
    resends: Option<u32>,
    now_ms: i64,
) -> Result<(), String> {
    ensure_hub_schema(conn)?;
    conn.execute(
        "UPDATE haru_hub_tasks
            SET nudged_at_ms = COALESCE(?1, nudged_at_ms),
                resends = COALESCE(?2, resends),
                updated_at_ms = ?3
          WHERE id = ?4",
        params![nudged_at_ms, resends, now_ms, id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Settle one request and, the first time only, return the recap body to
/// deliver. A retry returns `None` (the same message id already exists).
pub fn settle_and_recap_in_conn(
    conn: &Connection,
    room_id: &str,
    request_id: &str,
    mode: RecapMode,
    now_ms: i64,
    grace_ms: i64,
) -> Result<Option<String>, String> {
    let rows = list_request_in_conn(conn, room_id, request_id)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let last_activity = rows
        .iter()
        .map(|row| row.updated_at_ms)
        .max()
        .unwrap_or(now_ms);
    settle_and_recap_at_in_conn(
        conn,
        room_id,
        request_id,
        mode,
        now_ms,
        grace_ms,
        last_activity,
    )
}

fn settle_and_recap_at_in_conn(
    conn: &Connection,
    room_id: &str,
    request_id: &str,
    mode: RecapMode,
    now_ms: i64,
    grace_ms: i64,
    last_activity: i64,
) -> Result<Option<String>, String> {
    let rows = list_request_in_conn(conn, room_id, request_id)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let states: Vec<HubItemState> = rows.iter().map(|row| row.state).collect();
    if !matches!(
        settle_hub(&states, false, false, now_ms, last_activity, grace_ms),
        HubSettlement::Settled { .. }
    ) {
        return Ok(None);
    }
    let items: Vec<(String, HubItemState)> = rows
        .iter()
        .map(|row| (row.title.clone(), row.state))
        .collect();
    let Some(body) = recap_text(&items, mode) else {
        return Ok(None);
    };
    let message_id = recap_message_id(room_id, request_id, mode);
    let inserted = conn
        .execute(
            "INSERT INTO haru_hub_recaps (message_id, room_id, request_id, body, delivered_at_ms)
             VALUES (?1, ?2, ?3, ?4, NULL)
             ON CONFLICT(message_id) DO NOTHING",
            params![message_id, room_id, request_id, body],
        )
        .map_err(|e| e.to_string())?;
    if inserted == 1 {
        Ok(Some(body))
    } else {
        Ok(None)
    }
}

/// Mark a recap delivered; returns whether this call changed it.
pub fn mark_recap_delivered_in_conn(
    conn: &Connection,
    message_id: &str,
    now_ms: i64,
) -> Result<bool, String> {
    ensure_hub_schema(conn)?;
    let changed = conn
        .execute(
            "UPDATE haru_hub_recaps SET delivered_at_ms = ?1
              WHERE message_id = ?2 AND delivered_at_ms IS NULL",
            params![now_ms, message_id],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed == 1)
}

/// Mirror one Crew room task into the Hub store, so room dispatch and
/// settlement share one durable capacity table. Idempotent per
/// (room, request, key): a replay returns the stored row, a conflicting plan is
/// refused by [`admit_task_in_conn`].
pub fn mirror_room_task_in_conn(
    conn: &Connection,
    room_id: &str,
    request_id: &str,
    task_key: &str,
    title: &str,
    prompt: &str,
    now_ms: i64,
) -> Result<Option<HubTaskRow>, String> {
    let spec = super::hub::HubTaskSpec {
        key: task_key.to_string(),
        title: title.to_string(),
        task: prompt.to_string(),
        context: String::new(),
        kind: "room".to_string(),
    };
    let identity = HubTaskIdentity::for_task(request_id, &spec);
    match admit_task_in_conn(conn, room_id, &identity, title, prompt, now_ms)? {
        PlanAdmission::Conflict(reason) => Err(reason),
        PlanAdmission::New | PlanAdmission::Replay { .. } => conn
            .query_row(
                &format!(
                    "SELECT {ROW_COLS} FROM haru_hub_tasks
                      WHERE room_id = ?1 AND request_id = ?2 AND task_key = ?3"
                ),
                params![room_id, identity.request_id, identity.task_key],
                row_of,
            )
            .optional()
            .map_err(|e| e.to_string()),
    }
}

/// Settle the Hub row attached to a worker thread and return the recap body
/// the first time the request settles. A retry returns `None`.
pub fn settle_worker_and_recap_in_conn(
    conn: &Connection,
    thread_id: &str,
    state: HubItemState,
    result: Option<&str>,
    error: Option<&str>,
    mode: RecapMode,
    now_ms: i64,
    grace_ms: i64,
) -> Result<Option<String>, String> {
    ensure_hub_schema(conn)?;
    let row: Option<HubTaskRow> = conn
        .query_row(
            &format!("SELECT {ROW_COLS} FROM haru_hub_tasks WHERE worker_thread_id = ?1"),
            params![thread_id],
            row_of,
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(row) = row else {
        return Ok(None);
    };
    // The settle write itself must not restart the grace window.
    let last_activity_ms = row.updated_at_ms;
    set_state_in_conn(conn, &row.id, state, result, error, now_ms)?;
    settle_and_recap_at_in_conn(
        conn,
        &row.room_id,
        &row.request_id,
        mode,
        now_ms,
        grace_ms,
        last_activity_ms,
    )
}

/// One coordinator health pass over a hub's active workers.
///
/// Applies the pure ladder from [`super::hub::health_action`] and records the
/// result, returning only the rows that need a live action from the caller
/// (a nudge message, an interrupt/resend, or a "waiting on you" card).
pub fn sweep_health_in_conn(
    conn: &Connection,
    room_id: &str,
    now_ms: i64,
    rules: &super::hub::HealthRules,
) -> Result<Vec<(HubTaskRow, super::hub::HealthAction)>, String> {
    use super::hub::{health_action, HealthAction, WorkerObservation};
    ensure_hub_schema(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ROW_COLS} FROM haru_hub_tasks
              WHERE room_id = ?1 AND state IN {ACTIVE_STATES}
              ORDER BY created_at_ms ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows: Vec<HubTaskRow> = stmt
        .query_map(params![room_id], row_of)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    let mut actions = Vec::new();
    for row in rows {
        let observation = WorkerObservation {
            started_at_ms: row.created_at_ms,
            last_activity_ms: row.updated_at_ms,
            turn_seen: row.attempts > 0 || row.worker_thread_id.is_some(),
            nudged_at_ms: row.nudged_at_ms,
            resends: row.resends,
            // Tool-level timing is not mirrored in the hub row yet.
            in_tool_since_ms: None,
            waiting_on_user: row.state == HubItemState::Waiting,
        };
        let action = health_action(&observation, now_ms, rules);
        match action {
            HealthAction::None => continue,
            HealthAction::Nudge => {
                // A nudge is not worker activity: it must not reset the idle
                // clock that decides the next escalation.
                conn.execute(
                    "UPDATE haru_hub_tasks SET nudged_at_ms = ?1 WHERE id = ?2",
                    params![now_ms, row.id],
                )
                .map_err(|e| e.to_string())?;
            }
            HealthAction::ResendTask => {
                conn.execute(
                    "UPDATE haru_hub_tasks SET resends = resends + 1 WHERE id = ?1",
                    params![row.id],
                )
                .map_err(|e| e.to_string())?;
            }
            HealthAction::InterruptAndResend => {
                conn.execute(
                    "UPDATE haru_hub_tasks
                        SET state = 'queued', nudged_at_ms = NULL,
                            resends = resends + 1, updated_at_ms = ?1
                      WHERE id = ?2",
                    params![now_ms, row.id],
                )
                .map_err(|e| e.to_string())?;
            }
            HealthAction::MarkWaitingOnYou => {
                set_state_in_conn(
                    conn,
                    &row.id,
                    HubItemState::Waiting,
                    None,
                    Some("automatic recovery used up"),
                    now_ms,
                )?;
            }
        }
        if let Some(refreshed) = conn
            .query_row(
                &format!("SELECT {ROW_COLS} FROM haru_hub_tasks WHERE id = ?1"),
                params![row.id],
                row_of,
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            actions.push((refreshed, action));
        }
    }
    Ok(actions)
}

#[tauri::command]
pub async fn hub_context_get(
    app_handle: tauri::AppHandle,
    room_id: String,
) -> Result<HubContext, String> {
    let conn = crate::db::get_global_db_connection(&app_handle)?;
    read_context(&conn, &room_id)
}

#[tauri::command]
pub async fn hub_context_set(
    app_handle: tauri::AppHandle,
    room_id: String,
    instructions: String,
    memory_index: String,
    library_dir: Option<String>,
) -> Result<HubContext, String> {
    let conn = crate::db::get_global_db_connection(&app_handle)?;
    let context = HubContext {
        instructions,
        memory_index,
        library_dir: library_dir
            .map(|dir| dir.trim().to_string())
            .filter(|dir| !dir.is_empty()),
    };
    write_context(&conn, &room_id, &context, now_ms())?;
    Ok(context)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::hub::{HealthAction, HealthRules, HubTaskIdentity, HubTaskSpec};

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_hub_schema(&conn).unwrap();
        conn
    }

    fn identity(key: &str, task: &str) -> HubTaskIdentity {
        HubTaskIdentity::for_task(
            "req-1",
            &HubTaskSpec {
                key: key.to_string(),
                title: format!("Title {key}"),
                task: task.to_string(),
                context: String::new(),
                kind: "edit".to_string(),
            },
        )
    }

    #[test]
    fn context_round_trips() {
        let conn = conn();
        assert_eq!(
            read_context(&conn, "room-1").unwrap(),
            HubContext::default()
        );
        let context = HubContext {
            instructions: "run focused tests".to_string(),
            memory_index: "small diffs".to_string(),
            library_dir: Some("C:/lib".to_string()),
        };
        write_context(&conn, "room-1", &context, 1).unwrap();
        assert_eq!(read_context(&conn, "room-1").unwrap(), context);
        // Another room does not inherit it.
        assert_eq!(
            read_context(&conn, "room-2").unwrap(),
            HubContext::default()
        );
    }

    #[test]
    fn admission_is_new_then_replay_then_conflict() {
        let conn = conn();
        let first = identity("api", "do it");
        assert_eq!(
            admit_task_in_conn(&conn, "room-1", &first, "API", "prompt", 1).unwrap(),
            PlanAdmission::New
        );
        assert!(matches!(
            admit_task_in_conn(&conn, "room-1", &first, "API", "prompt", 2).unwrap(),
            PlanAdmission::Replay { .. }
        ));
        let changed = identity("api", "a different plan");
        assert!(matches!(
            admit_task_in_conn(&conn, "room-1", &changed, "API", "prompt", 3).unwrap(),
            PlanAdmission::Conflict(_)
        ));
        // Exactly one row exists for the key.
        assert_eq!(
            list_request_in_conn(&conn, "room-1", "req-1")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn capacity_claim_respects_both_caps_and_recovers_stale_starts() {
        let conn = conn();
        for index in 0..4 {
            let id = identity(&format!("k{index}"), "work");
            admit_task_in_conn(&conn, "room-1", &id, "T", "P", index as i64).unwrap();
        }
        // Hub cap 2, global cap 8: two claim.
        let claimed = claim_capacity_in_conn(&conn, "room-1", 2, 8, 10).unwrap();
        assert_eq!(claimed.len(), 2);
        // Hub is full.
        assert!(claim_capacity_in_conn(&conn, "room-1", 2, 8, 11)
            .unwrap()
            .is_empty());

        // A second hub with a global cap of 3 (2 held) gets one slot.
        for index in 0..2 {
            let id = identity(&format!("b{index}"), "other");
            admit_task_in_conn(&conn, "room-2", &id, "T", "P", index as i64).unwrap();
        }
        let other = claim_capacity_in_conn(&conn, "room-2", 8, 3, 12).unwrap();
        assert_eq!(other.len(), 1);

        // A starting row that never reported is recovered after the stale window.
        let stale = reconcile_stale_starting_in_conn(&conn, 12 + STALE_STARTING_MS + 1).unwrap();
        assert!(stale >= 1);
    }

    #[test]
    fn settlement_writes_one_recap() {
        let conn = conn();
        let id = identity("api", "work");
        admit_task_in_conn(&conn, "room-1", &id, "API", "P", 1).unwrap();
        let row = list_request_in_conn(&conn, "room-1", "req-1")
            .unwrap()
            .remove(0);
        attach_worker_in_conn(&conn, &row.id, "thread-1", 2).unwrap();
        set_state_in_conn(&conn, &row.id, HubItemState::Completed, Some("ok"), None, 3).unwrap();

        // Still inside the grace window.
        assert_eq!(
            settle_and_recap_in_conn(&conn, "room-1", "req-1", RecapMode::PerRequest, 4, 60)
                .unwrap(),
            None
        );
        let recap =
            settle_and_recap_in_conn(&conn, "room-1", "req-1", RecapMode::PerRequest, 100, 60)
                .unwrap()
                .expect("recap");
        assert!(recap.contains("API"), "{recap}");
        // A retry returns nothing and does not duplicate the message.
        assert_eq!(
            settle_and_recap_in_conn(&conn, "room-1", "req-1", RecapMode::PerRequest, 101, 60)
                .unwrap(),
            None
        );
        let message_id = recap_message_id("room-1", "req-1", RecapMode::PerRequest);
        assert!(mark_recap_delivered_in_conn(&conn, &message_id, 102).unwrap());
        assert!(!mark_recap_delivered_in_conn(&conn, &message_id, 103).unwrap());
    }

    #[test]
    fn health_sweep_nudges_then_requeues_then_waits_on_you() {
        let conn = conn();
        let rules = HealthRules::default();
        let id = identity("api", "work");
        admit_task_in_conn(&conn, "room-1", &id, "API", "P", 0).unwrap();
        let claimed = claim_capacity_in_conn(&conn, "room-1", 8, 8, 0).unwrap();
        assert_eq!(claimed.len(), 1);
        attach_worker_in_conn(&conn, &claimed[0].id, "thread-1", 0).unwrap();

        // Idle past the threshold -> nudge, without resetting the idle clock.
        let actions = sweep_health_in_conn(&conn, "room-1", rules.idle_ms, &rules).unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].1, HealthAction::Nudge);
        assert_eq!(actions[0].0.nudged_at_ms, Some(rules.idle_ms));

        // Still quiet after the nudge window -> interrupt and requeue once.
        let after = rules.idle_ms + rules.post_nudge_ms;
        let actions = sweep_health_in_conn(&conn, "room-1", after, &rules).unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].1, HealthAction::InterruptAndResend);
        assert_eq!(actions[0].0.state, HubItemState::Queued);
        assert_eq!(actions[0].0.resends, 1);

        // Re-dispatch, then the recovery budget is spent: hand it to the person.
        let reclaimed = claim_capacity_in_conn(&conn, "room-1", 8, 8, after + 1).unwrap();
        attach_worker_in_conn(&conn, &reclaimed[0].id, "thread-2", after + 1).unwrap();
        let idle_again = after + 1 + rules.idle_ms;
        let actions = sweep_health_in_conn(&conn, "room-1", idle_again, &rules).unwrap();
        assert_eq!(actions[0].1, HealthAction::Nudge);
        let actions =
            sweep_health_in_conn(&conn, "room-1", idle_again + rules.post_nudge_ms, &rules)
                .unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].1, HealthAction::MarkWaitingOnYou);
        assert_eq!(actions[0].0.state, HubItemState::Waiting);
    }

    #[test]
    fn room_tasks_mirror_once_and_settle_to_one_recap() {
        let conn = conn();
        let first =
            mirror_room_task_in_conn(&conn, "room-1", "msg-1", "Login Fix", "Login", "fix it", 1)
                .unwrap()
                .expect("row");
        let replay =
            mirror_room_task_in_conn(&conn, "room-1", "msg-1", "Login Fix", "Login", "fix it", 2)
                .unwrap()
                .expect("same row");
        assert_eq!(first.id, replay.id);
        // A conflicting plan under the same key is refused, not forked.
        assert!(mirror_room_task_in_conn(
            &conn,
            "room-1",
            "msg-1",
            "Login Fix",
            "Login",
            "different",
            3
        )
        .is_err());

        attach_worker_in_conn(&conn, &first.id, "thread-9", 4).unwrap();
        // Inside the grace window: settled state, no recap yet.
        assert_eq!(
            settle_worker_and_recap_in_conn(
                &conn,
                "thread-9",
                HubItemState::Completed,
                Some("ok"),
                None,
                RecapMode::PerRequest,
                5,
                60
            )
            .unwrap(),
            None
        );
        let recap = settle_worker_and_recap_in_conn(
            &conn,
            "thread-9",
            HubItemState::Completed,
            Some("ok"),
            None,
            RecapMode::PerRequest,
            100,
            60,
        )
        .unwrap()
        .expect("recap");
        assert!(recap.contains("Login"), "{recap}");
        // Retry is a no-op: one recap per request.
        assert_eq!(
            settle_worker_and_recap_in_conn(
                &conn,
                "thread-9",
                HubItemState::Completed,
                Some("ok"),
                None,
                RecapMode::PerRequest,
                101,
                60
            )
            .unwrap(),
            None
        );
    }
}
