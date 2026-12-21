//! Durable control-event outbox.
//!
//! `event_bus` broadcasts live and keeps a bounded in-memory ring. That is
//! enough for an attached WebView, but not for the two cases that matter after
//! a reload or a reconnect:
//!
//! * a remote/PWA client that sends `Last-Event-ID` after the ring has wrapped;
//! * a second window, or the same window after a reload, that was not attached
//!   when an approval/tool/finish event was published.
//!
//! This module persists the low-volume *control* events (tool lifecycle,
//! approvals, plans, phases, finish/error, supervision/world deltas) in the
//! user-global DB. Token/reasoning deltas stay live-only: they are cosmetic,
//! high-volume, and the durable thread projection already contains the final
//! text, so writing every token would turn the outbox into a write amplifier.
//!
//! Sequence numbers come from [`event_bus`] and are the same IDs the SSE
//! stream exposes as `Last-Event-ID`. On startup the bus asks us for the
//! highest persisted seq so a restart does not reuse IDs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};

use parking_lot::Mutex;
use rusqlite::{params, Connection};

use crate::event_bus::BusEvent;

/// Keep enough history for a phone that reconnects after a day, without
/// letting a long-lived install grow forever.
const MAX_PERSISTED_EVENTS: i64 = 50_000;
/// A single event payload over this is truncated before it is stored. Approval
/// previews and tool output are bounded upstream; this is a last-resort guard.
const MAX_PAYLOAD_BYTES: usize = 512 * 1024;
/// The bus replay path returns at most this many control events per query.
/// The caller can page with the returned seq.
pub const MAX_REPLAY: usize = 5_000;
/// Bounded hand-off from `publish` (any thread, including the agent loop) to
/// the single outbox writer thread. A full queue drops the event and bumps
/// [`dropped_count`] instead of ever blocking a run.
const WRITER_QUEUE_DEPTH: usize = 8_192;

static OUTBOX: OnceLock<Arc<Outbox>> = OnceLock::new();
static WRITER: OnceLock<mpsc::SyncSender<BusEvent>> = OnceLock::new();
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// A control event is anything that changes a run's observable state. The
/// high-frequency text deltas are deliberately excluded. Keep this list
/// explicit: a new delta-like event must not silently double the write rate.
pub fn is_volatile(event: &str) -> bool {
    matches!(
        event,
        "agent-stream:text_delta"
            | "agent-stream:reasoning_delta"
            | "session.text.delta"
            | "session.reasoning.delta"
    )
}

struct Outbox {
    conn: Mutex<Connection>,
}

impl Outbox {
    fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        conn.query_row("PRAGMA busy_timeout = 5000", [], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        let _ = conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        });
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS bus_events (
                seq        INTEGER PRIMARY KEY,
                event      TEXT NOT NULL,
                payload    TEXT NOT NULL,
                ts_ms      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_bus_events_ts ON bus_events(ts_ms);",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn max_seq(&self) -> i64 {
        self.conn
            .lock()
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM bus_events", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0)
    }

    fn record(&self, evt: &BusEvent) -> Result<(), String> {
        if is_volatile(&evt.event) {
            return Ok(());
        }
        let mut payload = serde_json::to_string(&evt.payload).map_err(|e| e.to_string())?;
        if payload.len() > MAX_PAYLOAD_BYTES {
            // Do not persist half a JSON document. A bounded marker is more
            // useful to a replaying UI than an unparsable row.
            payload = serde_json::json!({
                "truncated": true,
                "event": evt.event,
                "bytes": payload.len(),
            })
            .to_string();
        }
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO bus_events (seq, event, payload, ts_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![evt.seq as i64, evt.event, payload, evt.ts_ms as i64],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn replay(&self, after: u64, limit: usize) -> Vec<BusEvent> {
        let limit = limit.clamp(1, MAX_REPLAY) as i64;
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare(
            "SELECT seq, event, payload, ts_ms FROM bus_events
             WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2",
        ) {
            Ok(stmt) => stmt,
            Err(e) => {
                tracing::warn!("event outbox replay prepare failed: {e}");
                return Vec::new();
            }
        };
        let rows = stmt.query_map(params![after as i64, limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        });
        let Ok(rows) = rows else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for row in rows.flatten() {
            let (seq, event, payload, ts_ms) = row;
            let payload = serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null);
            out.push(BusEvent {
                event,
                payload,
                seq: seq.max(0) as u64,
                ts_ms: ts_ms.max(0) as u64,
            });
        }
        out
    }

    fn prune(&self) {
        let conn = self.conn.lock();
        let max = conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM bus_events", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0);
        let cutoff = max - MAX_PERSISTED_EVENTS;
        if cutoff <= 0 {
            return;
        }
        if let Err(e) = conn.execute("DELETE FROM bus_events WHERE seq <= ?1", params![cutoff]) {
            tracing::warn!("event outbox prune failed: {e}");
        }
    }
}

/// Open the user-global event DB and return the highest sequence already
/// persisted. Called once from `event_bus::init`.
///
/// Also starts the single writer thread. `publish` only ever hands events to
/// it through a bounded channel, so a slow disk (or a lock held by a replay)
/// can never stall the agent loop or the UI thread that published.
pub fn init(app: &tauri::AppHandle) -> Result<u64, String> {
    let path = crate::db::get_global_db_path(app)?;
    let outbox = Arc::new(Outbox::open(&path)?);
    let max = outbox.max_seq().max(0) as u64;
    outbox.prune();

    let (tx, rx) = mpsc::sync_channel::<BusEvent>(WRITER_QUEUE_DEPTH);
    let writer = outbox.clone();
    std::thread::Builder::new()
        .name("haru-event-outbox".to_string())
        .spawn(move || {
            while let Ok(evt) = rx.recv() {
                if let Err(e) = writer.record(&evt) {
                    tracing::warn!(event = %evt.event, "event outbox write failed: {e}");
                }
            }
        })
        .map_err(|e| format!("event outbox writer thread: {e}"))?;

    let _ = OUTBOX.set(outbox);
    let _ = WRITER.set(tx);
    Ok(max)
}

/// Hand one published control event to the writer without blocking.
///
/// Best-effort by design: the live bus and the in-memory ring have already
/// delivered it. If the bounded queue is full the event is dropped and counted
/// rather than stalling the caller (a run loop must never wait on an outbox).
pub fn record(evt: &BusEvent) {
    if is_volatile(&evt.event) {
        return;
    }
    let Some(writer) = WRITER.get() else {
        return;
    };
    let _ = try_enqueue(writer, evt, &DROPPED);
}

/// Bounded, non-blocking enqueue. Returns whether the event was accepted;
/// a rejected event increments `dropped`.
fn try_enqueue(writer: &mpsc::SyncSender<BusEvent>, evt: &BusEvent, dropped: &AtomicU64) -> bool {
    match writer.try_send(evt.clone()) {
        Ok(()) => true,
        Err(_) => {
            dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
    }
}

/// Number of control events dropped because the writer queue was full.
/// Diagnostics only: dropping is intentional backpressure for a best-effort
/// durable log, never a correctness signal.
pub fn dropped_count() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}

/// Durable control events with `seq > after`, oldest first.
pub fn replay(after: u64, limit: usize) -> Vec<BusEvent> {
    OUTBOX
        .get()
        .map(|outbox| outbox.replay(after, limit))
        .unwrap_or_default()
}

/// Highest persisted sequence, for tests/diagnostics.
pub fn max_seq() -> u64 {
    OUTBOX
        .get()
        .map(|outbox| outbox.max_seq().max(0) as u64)
        .unwrap_or(0)
}

/// Path used by the app (also the hint for developers looking for the file).
pub fn path_for(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    crate::db::get_global_db_path(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("haru-outbox-{tag}-{}.db", uuid::Uuid::new_v4()))
    }

    fn evt(seq: u64, event: &str) -> BusEvent {
        BusEvent {
            event: event.to_string(),
            payload: serde_json::json!({ "n": seq }),
            seq,
            ts_ms: seq * 10,
        }
    }

    #[test]
    fn control_events_survive_reopen_and_deltas_do_not() {
        let path = temp_path("reopen");
        {
            let outbox = Outbox::open(&path).unwrap();
            outbox.record(&evt(1, "session.tool.started")).unwrap();
            outbox.record(&evt(2, "session.text.delta")).unwrap();
            outbox.record(&evt(3, "session.tool.success")).unwrap();
            assert_eq!(outbox.max_seq(), 3);
        }
        {
            let outbox = Outbox::open(&path).unwrap();
            let replayed = outbox.replay(0, 10);
            assert_eq!(
                replayed
                    .iter()
                    .map(|e| e.event.as_str())
                    .collect::<Vec<_>>(),
                vec!["session.tool.started", "session.tool.success"]
            );
            assert_eq!(replayed[1].seq, 3);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn replay_is_strictly_after_the_cursor_and_ordered() {
        let path = temp_path("cursor");
        let outbox = Outbox::open(&path).unwrap();
        for seq in 1..=5 {
            outbox.record(&evt(seq, "session.phase.entered")).unwrap();
        }
        let replayed = outbox.replay(2, 10);
        assert_eq!(
            replayed.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(outbox.replay(5, 10).len(), 0);
        let _ = std::fs::remove_file(&path);
    }

    /// The hand-off to the writer thread is bounded: a full queue rejects the
    /// event immediately and counts it. It must never wait for the writer.
    #[test]
    fn a_full_writer_queue_drops_instead_of_blocking() {
        let (tx, rx) = mpsc::sync_channel(1);
        let dropped = AtomicU64::new(0);
        assert!(try_enqueue(&tx, &evt(1, "session.phase.entered"), &dropped));

        let started = std::time::Instant::now();
        assert!(!try_enqueue(
            &tx,
            &evt(2, "session.phase.entered"),
            &dropped
        ));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "a full writer queue must reject immediately, not block"
        );
        assert_eq!(dropped.load(Ordering::Relaxed), 1);

        // Draining the queue makes room again.
        assert_eq!(rx.recv().unwrap().seq, 1);
        assert!(try_enqueue(&tx, &evt(3, "session.phase.entered"), &dropped));
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn oversized_payloads_become_a_parseable_marker() {
        let path = temp_path("oversize");
        let outbox = Outbox::open(&path).unwrap();
        let mut big = evt(1, "session.tool.success");
        big.payload = serde_json::json!({ "blob": "x".repeat(MAX_PAYLOAD_BYTES + 32) });
        outbox.record(&big).unwrap();
        let replayed = outbox.replay(0, 1);
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].payload["truncated"], true);
        let _ = std::fs::remove_file(&path);
    }
}
