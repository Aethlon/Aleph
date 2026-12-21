//! Durable chat markers for things that are not file checkpoints.
//!
//! A model change, a thinking-level change and a context compaction are state
//! transitions the user should be able to see in the transcript. They are not
//! git snapshots, so they live in their own table instead of being forced into
//! `harness_thread_checkpoints` where the Restore action would be a lie.
//!
//! The payload is deliberately JSON: the UI renders each kind differently and
//! the backend never needs to understand the fields.

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tauri::AppHandle;

use super::instructions::durable;
use super::instructions::layer::InstructionSnapshot;
use super::instructions::InstructionFingerprints;

/// `source -> new hash`, or `source -> "removed"` when the source disappeared.
type InstructionDelta = BTreeMap<String, String>;

const REMOVED: &str = "removed";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadMarker {
    pub id: String,
    pub thread_id: String,
    pub session_id: Option<String>,
    pub kind: String,
    pub payload: serde_json::Value,
    pub created_at_ms: i64,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    init_tables(&conn)?;
    Ok(conn)
}

fn init_tables(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS harness_thread_markers (
           id TEXT PRIMARY KEY,
           thread_id TEXT NOT NULL,
           session_id TEXT,
           kind TEXT NOT NULL,
           payload TEXT NOT NULL,
           created_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_harness_thread_markers_thread
           ON harness_thread_markers (thread_id, created_at_ms ASC);
         CREATE TABLE IF NOT EXISTS harness_thread_instruction_state (
           thread_id TEXT PRIMARY KEY,
           fingerprints TEXT NOT NULL,
           request_at_ms INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())?;
    // The full layer text of every applied revision lives beside these
    // references, content-addressed by the hashes stored above.
    durable::ensure_schema(conn)
}

fn row_marker(row: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadMarker> {
    let payload: String = row.get(4)?;
    Ok(ThreadMarker {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        session_id: row.get(2)?,
        kind: row.get(3)?,
        payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
        created_at_ms: row.get(5)?,
    })
}

/// Record a marker. `kind` is a stable wire value (`profile`, `compaction`,
/// `plan`, ...); the caller owns the payload.
pub fn add_marker(
    app: &AppHandle,
    thread_id: &str,
    session_id: Option<String>,
    kind: &str,
    payload: serde_json::Value,
) -> Result<ThreadMarker, String> {
    if thread_id.trim().is_empty() {
        return Err("A thread marker needs a thread id".to_string());
    }
    let marker = ThreadMarker {
        id: format!("mark-{}", uuid::Uuid::new_v4()),
        thread_id: thread_id.to_string(),
        session_id,
        kind: kind.to_string(),
        payload,
        created_at_ms: now_ms(),
    };
    let conn = db_conn(app)?;
    insert_marker(&conn, &marker)?;
    Ok(marker)
}

fn insert_marker(conn: &Connection, marker: &ThreadMarker) -> Result<(), String> {
    conn.execute(
        "INSERT INTO harness_thread_markers
           (id, thread_id, session_id, kind, payload, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            &marker.id,
            &marker.thread_id,
            &marker.session_id,
            &marker.kind,
            serde_json::to_string(&marker.payload).map_err(|e| e.to_string())?,
            marker.created_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Record custom instruction sources after the first successful provider step.
/// This is off the request path and sends only a post-commit refresh signal.
pub(super) fn record_applied_instructions(
    app: AppHandle,
    thread_id: String,
    session_id: String,
    request_at_ms: i64,
    current: InstructionFingerprints,
) {
    // The compiled snapshot is still in the process-wide content-addressed
    // cache at this point (it was just used for the prompt). Copy its text into
    // the blocking task so the exact revision this inference used is persisted,
    // not only its hash. If the entry was evicted the hashes are still recorded;
    // only the re-renderable text is lost, and the marker path keeps working.
    let snapshot = current
        .get(super::instructions::snapshot_total_hash_key())
        .and_then(|hash| super::instructions::shared_cache().get(hash))
        .map(|entry| entry.snapshot().clone());
    tokio::task::spawn_blocking(move || {
        let result = db_conn(&app).and_then(|mut conn| {
            sync_instruction_sources(
                &mut conn,
                &thread_id,
                &session_id,
                request_at_ms,
                current,
                snapshot.as_ref(),
            )
        });
        match result {
            Ok(delta) if !delta.is_empty() => crate::event_bus::session_event(
                &session_id,
                crate::events::SESSION_INSTRUCTIONS_UPDATED,
                serde_json::json!({ "thread_id": thread_id, "delta": delta }),
            ),
            Ok(_) => {}
            Err(err) => tracing::warn!(%err, "Could not record applied instruction sources"),
        }
    });
}

/// Pure diff, so the marker payload and the emitted event agree by construction.
fn instruction_delta(
    previous: &InstructionFingerprints,
    current: &InstructionFingerprints,
) -> InstructionDelta {
    let mut delta = InstructionDelta::new();
    for (name, hash) in current {
        // Per-task context (L7/L8) and the snapshot identity are stored, not
        // announced: only a real instruction change belongs in the transcript.
        if super::instructions::is_volatile_fingerprint_key(name) {
            continue;
        }
        if previous.get(name) != Some(hash) {
            delta.insert(name.clone(), hash.clone());
        }
    }
    for name in previous.keys() {
        if super::instructions::is_volatile_fingerprint_key(name) {
            continue;
        }
        if !current.contains_key(name) {
            delta.insert(name.clone(), REMOVED.to_owned());
        }
    }
    delta
}

fn sync_instruction_sources(
    conn: &mut Connection,
    thread_id: &str,
    session_id: &str,
    request_at_ms: i64,
    current: InstructionFingerprints,
    snapshot: Option<&InstructionSnapshot>,
) -> Result<InstructionDelta, String> {
    let txn = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let previous: Option<(String, i64)> = txn
        .query_row(
            "SELECT fingerprints, request_at_ms FROM harness_thread_instruction_state WHERE thread_id = ?1",
            [thread_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    // A late result from an older run must not roll back the thread baseline.
    if previous
        .as_ref()
        .is_some_and(|(_, previous_at)| *previous_at >= request_at_ms)
    {
        return Ok(InstructionDelta::new());
    }
    // Persist the text of the revision this inference used in the same
    // transaction as the baseline and the marker: a hash in thread state always
    // has a resolvable layer behind it.
    if let Some(snapshot) = snapshot {
        durable::persist_snapshot_in(&txn, snapshot, request_at_ms)?;
    }
    let delta = if let Some((fingerprints, _)) = previous {
        let previous: InstructionFingerprints =
            serde_json::from_str(&fingerprints).map_err(|e| e.to_string())?;
        let delta = instruction_delta(&previous, &current);
        if !delta.is_empty() {
            // The marker names the revision it moved to, so a transcript entry
            // can be tied back to the exact instruction identity in the state
            // row. Layer hashes live in that row; only changed sources are
            // announced.
            let mut payload = serde_json::json!({
                "sources": delta.keys().collect::<Vec<_>>()
            });
            if let Some(object) = payload.as_object_mut() {
                if let Some(revision) = current.get(super::instructions::snapshot_revision_key()) {
                    object.insert(
                        "revision".to_owned(),
                        serde_json::Value::String(revision.clone()),
                    );
                }
                if let Some(total_hash) =
                    current.get(super::instructions::snapshot_total_hash_key())
                {
                    object.insert(
                        "total_hash".to_owned(),
                        serde_json::Value::String(total_hash.clone()),
                    );
                }
            }
            insert_marker(
                &txn,
                &ThreadMarker {
                    id: format!("mark-{}", uuid::Uuid::new_v4()),
                    thread_id: thread_id.to_owned(),
                    session_id: Some(session_id.to_owned()),
                    kind: "instructions".to_owned(),
                    payload,
                    created_at_ms: request_at_ms,
                },
            )?;
        }
        delta
    } else {
        InstructionDelta::new()
    };
    txn.execute(
        "INSERT INTO harness_thread_instruction_state (thread_id, fingerprints, request_at_ms)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(thread_id) DO UPDATE SET fingerprints = excluded.fingerprints,
             request_at_ms = excluded.request_at_ms",
        params![
            thread_id,
            serde_json::to_string(&current).map_err(|e| e.to_string())?,
            request_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    txn.commit().map_err(|e| e.to_string())?;
    Ok(delta)
}

pub fn list_markers(app: &AppHandle, thread_id: &str) -> Result<Vec<ThreadMarker>, String> {
    let conn = db_conn(app)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, thread_id, session_id, kind, payload, created_at_ms
             FROM harness_thread_markers
             WHERE thread_id = ?1
             ORDER BY created_at_ms ASC LIMIT 500",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![thread_id], row_marker)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn harness_thread_marker_add(
    app_handle: AppHandle,
    thread_id: String,
    session_id: Option<String>,
    kind: String,
    payload: serde_json::Value,
) -> Result<ThreadMarker, String> {
    if kind == "instructions" {
        return Err("Instruction updates are recorded by the agent runtime".to_owned());
    }
    tauri::async_runtime::spawn_blocking(move || {
        add_marker(&app_handle, &thread_id, session_id, &kind, payload)
    })
    .await
    .map_err(|e| format!("harness_thread_marker_add join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_thread_marker_list(
    app_handle: AppHandle,
    thread_id: String,
) -> Result<Vec<ThreadMarker>, String> {
    tauri::async_runtime::spawn_blocking(move || list_markers(&app_handle, &thread_id))
        .await
        .map_err(|e| format!("harness_thread_marker_list join failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instruction_markers_track_only_applied_source_changes() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_tables(&conn).unwrap();
        let name = ".haru/instructions.json";
        let snapshot =
            |hash: &str| InstructionFingerprints::from([(name.to_owned(), hash.to_owned())]);
        let mut sync = |thread, at, fingerprints| {
            sync_instruction_sources(&mut conn, thread, "session", at, fingerprints, None).unwrap()
        };
        let delta = |hash: &str| InstructionDelta::from([(name.to_owned(), hash.to_owned())]);
        let removed = || InstructionDelta::from([(name.to_owned(), REMOVED.to_owned())]);
        // The first baseline is silent: no previous row, no delta, no marker.
        assert_eq!(
            sync("thread", 1, InstructionFingerprints::new()),
            InstructionDelta::new()
        );
        assert_eq!(
            sync("thread", 2, InstructionFingerprints::new()),
            InstructionDelta::new()
        );
        assert_eq!(sync("thread", 3, snapshot("first")), delta("first"));
        assert_eq!(
            sync("thread", 4, snapshot("first")),
            InstructionDelta::new()
        );
        assert_eq!(
            sync("other-thread", 4, snapshot("initial")),
            InstructionDelta::new()
        );
        assert_eq!(sync("thread", 5, snapshot("edited")), delta("edited"));
        assert_eq!(
            sync("thread", 4, snapshot("older run completed late")),
            InstructionDelta::new()
        );
        assert_eq!(sync("thread", 6, InstructionFingerprints::new()), removed());
        assert_eq!(
            sync("thread", 7, InstructionFingerprints::new()),
            InstructionDelta::new()
        );

        let mut stmt = conn
            .prepare(
                "SELECT payload, created_at_ms FROM harness_thread_markers ORDER BY created_at_ms",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(rows.len(), 3);
        for ((payload, timestamp), expected) in rows.into_iter().zip([3, 5, 6]) {
            assert_eq!(timestamp, expected);
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&payload).unwrap(),
                serde_json::json!({ "sources": [name] }),
            );
        }
    }

    #[test]
    fn instruction_delta_reports_changed_and_removed_sources() {
        let previous = InstructionFingerprints::from([
            ("same".to_owned(), "h1".to_owned()),
            ("edited".to_owned(), "h1".to_owned()),
            ("gone".to_owned(), "h1".to_owned()),
        ]);
        let current = InstructionFingerprints::from([
            ("same".to_owned(), "h1".to_owned()),
            ("edited".to_owned(), "h2".to_owned()),
            ("added".to_owned(), "h3".to_owned()),
        ]);
        let delta = instruction_delta(&previous, &current);
        assert_eq!(
            delta,
            InstructionDelta::from([
                ("edited".to_owned(), "h2".to_owned()),
                ("added".to_owned(), "h3".to_owned()),
                ("gone".to_owned(), REMOVED.to_owned()),
            ]),
        );
        assert!(!delta.contains_key("same"));
        // This map is the event's `delta` field verbatim: hashes or "removed".
        assert_eq!(
            serde_json::to_value(&delta).unwrap(),
            serde_json::json!({ "added": "h3", "edited": "h2", "gone": "removed" }),
        );
    }

    #[test]
    fn volatile_snapshot_keys_are_persisted_but_not_announced() {
        let previous = InstructionFingerprints::from([
            ("ark.snapshot.revision".to_owned(), "1".to_owned()),
            ("ark.snapshot.total_hash".to_owned(), "a".to_owned()),
            (
                "ark.layer.L7.context.harness_context".to_owned(),
                "a".to_owned(),
            ),
            ("ark.layer.L3.project.AGENTS.md".to_owned(), "h1".to_owned()),
        ]);
        let current = InstructionFingerprints::from([
            ("ark.snapshot.revision".to_owned(), "2".to_owned()),
            ("ark.snapshot.total_hash".to_owned(), "b".to_owned()),
            (
                "ark.layer.L7.context.harness_context".to_owned(),
                "b".to_owned(),
            ),
            ("ark.layer.L3.project.AGENTS.md".to_owned(), "h2".to_owned()),
        ]);
        let delta = instruction_delta(&previous, &current);
        assert_eq!(
            delta,
            InstructionDelta::from([(
                "ark.layer.L3.project.AGENTS.md".to_owned(),
                "h2".to_owned()
            )]),
            "only the stable instruction layer is announced"
        );

        // The synced state still keeps the full identity for the next compare.
        let mut conn = Connection::open_in_memory().unwrap();
        init_tables(&conn).unwrap();
        sync_instruction_sources(&mut conn, "thread", "session", 1, previous, None).unwrap();
        sync_instruction_sources(&mut conn, "thread", "session", 2, current.clone(), None).unwrap();
        let stored: String = conn
            .query_row(
                "SELECT fingerprints FROM harness_thread_instruction_state WHERE thread_id = 'thread'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let stored: InstructionFingerprints = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored, current);
    }

    #[test]
    fn the_applied_revision_text_is_durable_beside_its_hashes() {
        use crate::agent::instructions::{InstructionCompiler, InstructionSource};

        let mut compiler = InstructionCompiler::new();
        compiler.set(
            InstructionSource::HarnessPolicy {
                id: "safety".into(),
            },
            "Never print secrets.",
        );
        compiler.set(
            InstructionSource::ProjectRules {
                path: "AGENTS.md".into(),
            },
            "Use tabs.",
        );
        let compiled = compiler.compile();
        let fingerprints = super::super::instructions::snapshot_fingerprints(&compiled);

        let mut conn = Connection::open_in_memory().unwrap();
        init_tables(&conn).unwrap();
        sync_instruction_sources(
            &mut conn,
            "thread",
            "session",
            1,
            fingerprints,
            Some(compiled.snapshot()),
        )
        .unwrap();

        // The state row only has hashes...
        let stored: String = conn
            .query_row(
                "SELECT fingerprints FROM harness_thread_instruction_state WHERE thread_id = 'thread'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!stored.contains("Never print secrets."));
        // ...and the revision they name can still be re-rendered.
        let loaded = durable::load_snapshot(&conn, compiled.total_hash())
            .unwrap()
            .expect("the applied revision is re-renderable");
        assert_eq!(loaded.layers, compiled.layers());
        assert_eq!(loaded.revision, compiled.revision());
    }
}
