//! Durable user steers on top of the mailbox.
//!
//! A user steer is an ordinary mailbox row with a dedicated [`STEER_AGENT_ID`]
//! and [`STEER_KIND`], so it inherits the mailbox's project scoping,
//! idempotency key and large-payload blob storage without being mistaken for
//! continuation, follow-up or sub-agent traffic:
//!
//! * `run_id` is the exact run (session id) the steer belongs to.
//! * `idempotency_key` is `user_steer:<steer_id>`.
//! * the payload is the [`QueuedSteer`] JSON (`{ id, message }`), so a durable
//!   row converts to the in-memory queue entry without a second shape.
//!
//! Every function takes `&Connection` and runs plain statements, never its own
//! transaction. Callers may pass a [`rusqlite::Transaction`] (it derefs to
//! `Connection`) and get enqueue plus settlement in one atomic unit; a
//! rollback then discards both the row and its payload blob.
//!
//! Settlement is deliberately narrow: only `pending` rows of this run, agent
//! and kind are marked delivered or cancelled. A row claimed by a worker, or a
//! row of any other kind, is never touched.
//!
//! Each steer also carries a delivery mode (`delivery` column): `steer`
//! (the default) is delivered promptly, `queue` waits until the run is idle.
//! [`plan_delivery`] is the pure planner that decides, from the pending rows
//! in admission order, which ones one delivery boundary may take.

use rusqlite::{params, Connection};

use super::{
    enqueue as enqueue_mailbox, load_payload, MailboxEntry, NewMailboxMessage, COLUMNS,
    STATE_CANCELLED, STATE_PENDING, STATE_PROCESSED,
};
use crate::agent::harness::QueuedSteer;

pub use super::Delivery;

/// Mailbox agent identity owned by user steers. Nothing else enqueues under it.
pub const STEER_AGENT_ID: &str = "user-steer";

/// Mailbox kind of a durable user steer.
pub const STEER_KIND: &str = "user_steer";

/// One steer projected from its durable mailbox row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurableSteer {
    pub mailbox_id: String,
    pub project_dir: String,
    pub thread_id: Option<String>,
    /// The exact run (session id) this steer was admitted for.
    pub session_id: String,
    pub steer_id: String,
    pub message: String,
    /// `Steer` for prompt delivery, `Queue` for delivery only at idle.
    /// Rows admitted before the `delivery` column existed read as `Steer`.
    pub delivery: Delivery,
    pub state: String,
    pub created_at_ms: i64,
}

impl DurableSteer {
    pub fn is_pending(&self) -> bool {
        self.state == STATE_PENDING
    }

    pub fn is_queued(&self) -> bool {
        self.delivery == Delivery::Queue
    }

    /// A steered `move …` message: the delivery barrier [`plan_delivery`]
    /// never reorders across. The prefix match is literal and
    /// case-sensitive, after trimming leading whitespace. A queued
    /// `move …` message is an ordinary queued prompt, not a barrier.
    pub fn is_move_marker(&self) -> bool {
        self.delivery == Delivery::Steer && self.message.trim_start().starts_with("move ")
    }

    /// The in-memory queue shape the run loop already consumes.
    pub fn to_queued_steer(&self) -> QueuedSteer {
        QueuedSteer {
            id: self.steer_id.clone(),
            message: self.message.clone(),
        }
    }
}

impl From<&DurableSteer> for QueuedSteer {
    fn from(steer: &DurableSteer) -> Self {
        steer.to_queued_steer()
    }
}

/// Result of an idempotent admission. `inserted == false` means the steer id
/// already existed with the same text and `steer` is the original row.
#[derive(Debug, Clone)]
pub struct SteerEnqueueOutcome {
    pub steer: DurableSteer,
    pub inserted: bool,
}

fn steer_key(steer_id: &str) -> String {
    format!("{STEER_KIND}:{steer_id}")
}

fn project(conn: &Connection, entry: MailboxEntry) -> Result<DurableSteer, String> {
    let payload = load_payload(conn, &entry)?;
    let queued: QueuedSteer = serde_json::from_value(payload)
        .map_err(|e| format!("steer row {} has an invalid payload: {e}", entry.mailbox_id))?;
    if entry.idempotency_key != steer_key(&queued.id) {
        return Err(format!(
            "steer row {} payload id {} does not match its idempotency key {}",
            entry.mailbox_id, queued.id, entry.idempotency_key
        ));
    }
    Ok(DurableSteer {
        mailbox_id: entry.mailbox_id,
        project_dir: entry.project_dir,
        thread_id: entry.thread_id,
        session_id: entry.run_id.unwrap_or_default(),
        steer_id: queued.id,
        message: queued.message,
        // Unknown values (only reachable by hand-edited rows; the column
        // defaults to 'steer') fall back to prompt delivery rather than
        // stranding the steer in the queue.
        delivery: Delivery::parse(&entry.delivery).unwrap_or_default(),
        state: entry.state,
        created_at_ms: entry.created_at_ms,
    })
}

/// Admit one user steer for an exact run, with the default delivery mode
/// ([`Delivery::Steer`]). Use [`enqueue_with_delivery`] for queued delivery.
///
/// The `(project_dir, steer_id)` pair is the identity: a repeat with the same
/// text returns the original row (`inserted == false`, whatever its state),
/// while a repeat with different text is a conflict. Two steers with the same
/// text but distinct ids are two rows.
pub fn enqueue(
    conn: &Connection,
    project_dir: &str,
    thread_id: Option<&str>,
    session_id: &str,
    steer_id: &str,
    message: &str,
    now_ms: i64,
) -> Result<SteerEnqueueOutcome, String> {
    enqueue_with_delivery(
        conn,
        project_dir,
        thread_id,
        session_id,
        steer_id,
        message,
        Delivery::Steer,
        now_ms,
    )
}

/// Admit one user steer for an exact run, with an explicit delivery mode.
///
/// Same identity and conflict rules as [`enqueue`], plus: repeating an id
/// with the same text but a different delivery mode is a conflict — the
/// stored row is never mutated by a repeat admission, so the caller must
/// cancel and re-admit (before any delivery) to change its mode.
pub fn enqueue_with_delivery(
    conn: &Connection,
    project_dir: &str,
    thread_id: Option<&str>,
    session_id: &str,
    steer_id: &str,
    message: &str,
    delivery: Delivery,
    now_ms: i64,
) -> Result<SteerEnqueueOutcome, String> {
    if project_dir.trim().is_empty() {
        return Err("steer is missing its project directory".to_string());
    }
    if session_id.trim().is_empty() {
        return Err("steer is missing its run id".to_string());
    }
    if steer_id.trim().is_empty() {
        return Err("steer is missing its steer id".to_string());
    }
    if message.trim().is_empty() {
        return Err("steer is missing its message".to_string());
    }
    let queued = QueuedSteer {
        id: steer_id.to_string(),
        message: message.to_string(),
    };
    let payload =
        serde_json::to_value(&queued).map_err(|e| format!("serialize steer {steer_id}: {e}"))?;
    let mut msg = NewMailboxMessage::new(
        project_dir,
        STEER_AGENT_ID,
        STEER_KIND,
        payload,
        steer_key(steer_id),
    );
    msg.thread_id = thread_id.map(str::to_string);
    msg.run_id = Some(session_id.to_string());
    msg.delivery = delivery;

    let outcome = enqueue_mailbox(conn, &msg, now_ms)?;
    if outcome.inserted {
        return Ok(SteerEnqueueOutcome {
            steer: project(conn, outcome.entry)?,
            inserted: true,
        });
    }

    // The idempotency key is project-wide, so the same steer id under another
    // run, kind or agent must be refused instead of silently returning it.
    let existing = outcome.entry;
    if existing.agent_id != STEER_AGENT_ID
        || existing.kind != STEER_KIND
        || existing.run_id.as_deref() != Some(session_id)
    {
        return Err(format!(
            "steer id {steer_id} already belongs to a different mailbox message \
             (run {:?}, kind {})",
            existing.run_id, existing.kind
        ));
    }
    let steer = project(conn, existing)?;
    if steer.message != message {
        return Err(format!(
            "steer id {steer_id} already exists with different text"
        ));
    }
    if steer.delivery != delivery {
        return Err(format!(
            "steer id {steer_id} already exists with different delivery ({})",
            steer.delivery.as_str()
        ));
    }
    Ok(SteerEnqueueOutcome {
        steer,
        inserted: false,
    })
}

/// Pending steers for one exact run, in insertion order.
///
/// Use SQLite insertion order: wall time can repeat or move backwards.
pub fn list_pending(
    conn: &Connection,
    project_dir: &str,
    session_id: &str,
) -> Result<Vec<DurableSteer>, String> {
    list_pending_filtered(conn, project_dir, session_id, None)
}

/// Pending steers for one exact run in one delivery mode, in insertion order.
pub fn list_pending_delivery(
    conn: &Connection,
    project_dir: &str,
    session_id: &str,
    delivery: Delivery,
) -> Result<Vec<DurableSteer>, String> {
    list_pending_filtered(conn, project_dir, session_id, Some(delivery))
}

fn list_pending_filtered(
    conn: &Connection,
    project_dir: &str,
    session_id: &str,
    delivery: Option<Delivery>,
) -> Result<Vec<DurableSteer>, String> {
    if project_dir.trim().is_empty() || session_id.trim().is_empty() {
        return Err("steer list needs a project directory and a run id".to_string());
    }
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM agent_mailboxes
              WHERE project_dir = ?1 AND run_id = ?2
                AND agent_id = ?3 AND kind = ?4 AND state = ?5
                AND (?6 IS NULL OR delivery = ?6)
              ORDER BY rowid ASC"
        ))
        .map_err(|e| format!("prepare steer list: {e}"))?;
    let rows = stmt
        .query_map(
            params![
                project_dir,
                session_id,
                STEER_AGENT_ID,
                STEER_KIND,
                STATE_PENDING,
                delivery.map(|d| d.as_str())
            ],
            super::row_to_entry,
        )
        .map_err(|e| format!("list steers: {e}"))?;
    let entries = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read steer row: {e}"))?;
    drop(stmt);
    entries
        .into_iter()
        .map(|entry| project(conn, entry))
        .collect()
}

/// Pending steers of one run in the in-memory queue shape.
pub fn list_pending_queued(
    conn: &Connection,
    project_dir: &str,
    session_id: &str,
) -> Result<Vec<QueuedSteer>, String> {
    Ok(list_pending(conn, project_dir, session_id)?
        .iter()
        .map(DurableSteer::to_queued_steer)
        .collect())
}

/// Pure delivery plan for one boundary over a run's pending steers.
///
/// `pending` is taken in admission (insertion) order — the order
/// [`list_pending`] returns; this function never re-sorts by timestamp. It
/// returns references to the items this boundary may deliver, in delivery
/// order. Items not returned stay pending; the caller settles only the
/// returned ids (see [`mark_delivered`]) and must apply any cancel, steer
/// or queue change it wants before planning, so a change lands before the
/// delivery it affects.
///
/// Rules:
///
/// * Steered items come first, in admission (FIFO) order.
/// * At most one queued item is planned per call: the earliest queued item,
///   placed after every steered item. Remaining queued items stay pending
///   for a later boundary — queued prompts promote one at a time.
/// * A steered `move …` message ([`DurableSteer::is_move_marker`]) is a
///   barrier: only items admitted at or before the first such marker are
///   considered, so nothing after a move is pulled ahead of (or planned
///   together with) items from before it in this call. Items after the
///   marker stay pending for the next boundary, where the marker is gone
///   (delivered) and the same rule applies afresh.
pub fn plan_delivery(pending: &[DurableSteer]) -> Vec<&DurableSteer> {
    let prefix_end = pending
        .iter()
        .position(|steer| steer.is_move_marker())
        .map(|index| index + 1)
        .unwrap_or(pending.len());
    let considered = &pending[..prefix_end];
    let mut plan: Vec<&DurableSteer> = considered
        .iter()
        .filter(|steer| steer.delivery == Delivery::Steer)
        .collect();
    if let Some(queued) = considered
        .iter()
        .find(|steer| steer.delivery == Delivery::Queue)
    {
        plan.push(queued);
    }
    plan
}

fn settle(
    conn: &Connection,
    project_dir: &str,
    session_id: &str,
    steer_ids: &[&str],
    state: &str,
    now_ms: i64,
) -> Result<usize, String> {
    if project_dir.trim().is_empty() || session_id.trim().is_empty() {
        return Err("steer settlement needs a project directory and a run id".to_string());
    }
    if steer_ids.is_empty() {
        return Ok(0);
    }
    let mut stmt = conn
        .prepare(
            "UPDATE agent_mailboxes
                SET state = ?1, processed_at_ms = ?2, updated_at_ms = ?2
              WHERE project_dir = ?3 AND run_id = ?4
                AND agent_id = ?5 AND kind = ?6
                AND state = ?7 AND idempotency_key = ?8",
        )
        .map_err(|e| format!("prepare steer settlement: {e}"))?;
    let mut changed = 0usize;
    for steer_id in steer_ids {
        if steer_id.trim().is_empty() {
            return Err("steer settlement needs a non-empty steer id".to_string());
        }
        changed += stmt
            .execute(params![
                state,
                now_ms,
                project_dir,
                session_id,
                STEER_AGENT_ID,
                STEER_KIND,
                STATE_PENDING,
                steer_key(steer_id),
            ])
            .map_err(|e| format!("settle steer {steer_id}: {e}"))?;
    }
    Ok(changed)
}

/// Mark exact steers of this run as delivered. Returns the rows changed.
///
/// Only pending steer rows are eligible: a claimed row belongs to its worker
/// and a row of another kind is never matched.
pub fn mark_delivered(
    conn: &Connection,
    project_dir: &str,
    session_id: &str,
    steer_ids: &[&str],
    now_ms: i64,
) -> Result<usize, String> {
    settle(
        conn,
        project_dir,
        session_id,
        steer_ids,
        STATE_PROCESSED,
        now_ms,
    )
}

/// Cancel exact pending steers of this run. Returns the rows changed.
pub fn cancel(
    conn: &Connection,
    project_dir: &str,
    session_id: &str,
    steer_ids: &[&str],
    now_ms: i64,
) -> Result<usize, String> {
    settle(
        conn,
        project_dir,
        session_id,
        steer_ids,
        STATE_CANCELLED,
        now_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::mailbox::{
        claim_kind, ensure_schema, ClaimOptions, NewMailboxMessage, MAX_INLINE_PAYLOAD_BYTES,
    };

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn
    }

    fn steer(conn: &Connection, run: &str, id: &str, text: &str, now: i64) -> SteerEnqueueOutcome {
        enqueue(conn, "/p", Some("t1"), run, id, text, now).unwrap()
    }

    fn ids(conn: &Connection, run: &str) -> Vec<String> {
        list_pending(conn, "/p", run)
            .unwrap()
            .into_iter()
            .map(|steer| steer.steer_id)
            .collect()
    }

    fn state_of(conn: &Connection, steer_id: &str) -> String {
        conn.query_row(
            "SELECT state FROM agent_mailboxes WHERE idempotency_key = ?1",
            [steer_key(steer_id)],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn enqueue_is_idempotent_for_the_same_id_and_text() {
        let conn = db();
        let first = steer(&conn, "run-1", "s1", "look at the failing test", 10);
        assert!(first.inserted);
        let second = steer(&conn, "run-1", "s1", "look at the failing test", 20);
        assert!(!second.inserted);
        assert_eq!(second.steer.mailbox_id, first.steer.mailbox_id);
        assert_eq!(second.steer.created_at_ms, 10);
        assert_eq!(list_pending(&conn, "/p", "run-1").unwrap().len(), 1);
    }

    #[test]
    fn duplicate_id_with_different_text_is_a_conflict() {
        let conn = db();
        steer(&conn, "run-1", "s1", "original instruction", 1);
        let err = enqueue(&conn, "/p", None, "run-1", "s1", "different text", 2).unwrap_err();
        assert!(err.contains("different text"), "{err}");
        // The original row is untouched.
        let pending = list_pending(&conn, "/p", "run-1").unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].message, "original instruction");
        // The same id under another run is a conflict, not a silent no-op.
        let err = enqueue(&conn, "/p", None, "run-2", "s1", "original instruction", 3).unwrap_err();
        assert!(err.contains("different mailbox message"), "{err}");
    }

    #[test]
    fn identical_text_with_distinct_ids_stays_distinct() {
        let conn = db();
        let first = steer(&conn, "run-1", "s1", "same words", 1);
        let second = steer(&conn, "run-1", "s2", "same words", 2);
        assert!(first.inserted && second.inserted);
        assert_ne!(first.steer.mailbox_id, second.steer.mailbox_id);
        assert_eq!(ids(&conn, "run-1"), vec!["s1", "s2"]);
    }

    #[test]
    fn rollback_discards_enqueue_and_settlement() {
        let mut conn = db();
        let big = "x".repeat(MAX_INLINE_PAYLOAD_BYTES + 1);
        {
            let tx = conn.transaction().unwrap();
            enqueue(&tx, "/p", None, "run-1", "s1", &big, 1).unwrap();
            assert_eq!(mark_delivered(&tx, "/p", "run-1", &["s1"], 2).unwrap(), 1);
            tx.rollback().unwrap();
        }
        assert!(list_pending(&conn, "/p", "run-1").unwrap().is_empty());
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_mailboxes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
        let blobs: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_mailbox_payloads", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(blobs, 0);

        // A settlement rolled back leaves the steer pending.
        steer(&conn, "run-1", "s1", "still here", 3);
        {
            let tx = conn.transaction().unwrap();
            assert_eq!(cancel(&tx, "/p", "run-1", &["s1"], 4).unwrap(), 1);
            tx.rollback().unwrap();
        }
        assert_eq!(ids(&conn, "run-1"), vec!["s1"]);
        assert!(list_pending(&conn, "/p", "run-1").unwrap()[0].is_pending());
    }

    #[test]
    fn large_payloads_round_trip_through_the_blob_table() {
        let conn = db();
        let big = "y".repeat(MAX_INLINE_PAYLOAD_BYTES + 1);
        let outcome = steer(&conn, "run-1", "big", &big, 1);
        let (inline, hash): (String, Option<String>) = conn
            .query_row(
                "SELECT payload_json, payload_blob_hash FROM agent_mailboxes
                  WHERE mailbox_id = ?1",
                [&outcome.steer.mailbox_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(inline.is_empty());
        assert!(hash.is_some());

        let pending = list_pending(&conn, "/p", "run-1").unwrap();
        assert_eq!(pending[0].message, big);
        assert_eq!(pending[0].to_queued_steer().message, big);

        // The same id and text still dedupes when the payload lives in a blob.
        let again = steer(&conn, "run-1", "big", &big, 2);
        assert!(!again.inserted);
        assert_eq!(again.steer.mailbox_id, outcome.steer.mailbox_id);
    }

    #[test]
    fn clock_rollback_cannot_reorder_steers() {
        let conn = db();
        steer(&conn, "run-a", "first", "one", 100);
        steer(&conn, "run-a", "second", "two", 90);
        assert_eq!(ids(&conn, "run-a"), vec!["first", "second"]);
    }

    #[test]
    fn list_pending_is_ordered_and_scoped_to_the_exact_run() {
        let mut conn = db();
        steer(&conn, "run-a", "a1", "one", 10);
        steer(&conn, "run-b", "b1", "other run", 10);
        steer(&conn, "run-a", "a2", "two", 10);
        steer(&conn, "run-a", "a3", "three", 10);

        // Same agent, different kind: never listed as a steer.
        let mut foreign = NewMailboxMessage::new(
            "/p",
            STEER_AGENT_ID,
            "child_result",
            serde_json::json!({ "summary": "not a steer" }),
            "foreign",
        );
        foreign.run_id = Some("run-a".to_string());
        enqueue_mailbox(&conn, &foreign, 10).unwrap();

        // Same kind, different run: never listed for run-a.
        assert_eq!(ids(&conn, "run-a"), vec!["a1", "a2", "a3"]);
        assert_eq!(ids(&conn, "run-b"), vec!["b1"]);
        assert!(ids(&conn, "run-missing").is_empty());

        // A claimed row leaves the pending list; the rest keep their order.
        let claimed = claim_kind(
            &mut conn,
            &ClaimOptions {
                project_dir: "/p".into(),
                agent_id: STEER_AGENT_ID.into(),
                owner: "worker".into(),
                lease_ms: 60_000,
            },
            STEER_KIND,
            20,
        )
        .unwrap()
        .unwrap();
        assert_eq!(claimed.idempotency_key, steer_key("a1"));
        assert_eq!(ids(&conn, "run-a"), vec!["a2", "a3"]);
    }

    #[test]
    fn settlement_only_touches_exact_pending_steers_of_the_run() {
        let mut conn = db();
        steer(&conn, "run-a", "a1", "one", 1);
        steer(&conn, "run-a", "a2", "two", 2);
        steer(&conn, "run-b", "b1", "other run", 3);

        // Wrong run: nothing matches.
        assert_eq!(mark_delivered(&conn, "/p", "run-b", &["a1"], 4).unwrap(), 0);
        assert_eq!(mark_delivered(&conn, "/p", "run-a", &["a1"], 5).unwrap(), 1);
        // Repeating the same settlement is a no-op.
        assert_eq!(mark_delivered(&conn, "/p", "run-a", &["a1"], 6).unwrap(), 0);
        assert_eq!(cancel(&conn, "/p", "run-a", &["a2"], 7).unwrap(), 1);
        assert!(list_pending(&conn, "/p", "run-a").unwrap().is_empty());
        assert_eq!(ids(&conn, "run-b"), vec!["b1"]);

        assert_eq!(state_of(&conn, "a1"), STATE_PROCESSED);
        assert_eq!(state_of(&conn, "a2"), STATE_CANCELLED);
        assert_eq!(state_of(&conn, "b1"), STATE_PENDING);

        // A claimed steer belongs to its worker: neither settle path takes it.
        steer(&conn, "run-a", "a3", "three", 8);
        let claim_options = ClaimOptions {
            project_dir: "/p".into(),
            agent_id: STEER_AGENT_ID.into(),
            owner: "worker".into(),
            lease_ms: 60_000,
        };
        // b1 was admitted before a3, so it is claimed first.
        let claimed = claim_kind(&mut conn, &claim_options, STEER_KIND, 9)
            .unwrap()
            .unwrap();
        assert_eq!(claimed.idempotency_key, steer_key("b1"));
        let claimed = claim_kind(&mut conn, &claim_options, STEER_KIND, 9)
            .unwrap()
            .unwrap();
        assert_eq!(claimed.idempotency_key, steer_key("a3"));
        assert_eq!(
            mark_delivered(&conn, "/p", "run-a", &["a3"], 10).unwrap(),
            0
        );
        assert_eq!(cancel(&conn, "/p", "run-a", &["a3"], 10).unwrap(), 0);
        assert_eq!(state_of(&conn, "a3"), super::super::STATE_CLAIMED);
    }

    #[test]
    fn durable_steers_project_to_the_in_memory_queue_shape() {
        let conn = db();
        steer(&conn, "run-1", "s1", "hello", 1);
        let pending = list_pending(&conn, "/p", "run-1").unwrap();
        let expected = QueuedSteer {
            id: "s1".into(),
            message: "hello".into(),
        };
        assert_eq!(pending[0].to_queued_steer(), expected);
        assert_eq!(QueuedSteer::from(&pending[0]), expected);
        assert_eq!(
            list_pending_queued(&conn, "/p", "run-1").unwrap(),
            vec![expected]
        );
    }

    #[test]
    fn delivery_defaults_to_steer_and_queued_delivery_filters() {
        let conn = db();
        let prompt = steer(&conn, "run-1", "s1", "prompt delivery", 1);
        assert_eq!(prompt.steer.delivery, Delivery::Steer);
        assert!(!prompt.steer.is_queued());

        let queued = enqueue_with_delivery(
            &conn,
            "/p",
            Some("t1"),
            "run-1",
            "q1",
            "queued delivery",
            Delivery::Queue,
            2,
        )
        .unwrap();
        assert!(queued.inserted);
        assert_eq!(queued.steer.delivery, Delivery::Queue);
        assert!(queued.steer.is_queued());

        // The unfiltered list keeps admission order across both modes.
        assert_eq!(ids(&conn, "run-1"), vec!["s1", "q1"]);
        let steered = list_pending_delivery(&conn, "/p", "run-1", Delivery::Steer).unwrap();
        assert_eq!(steered.len(), 1);
        assert_eq!(steered[0].steer_id, "s1");
        let queued_only = list_pending_delivery(&conn, "/p", "run-1", Delivery::Queue).unwrap();
        assert_eq!(queued_only.len(), 1);
        assert_eq!(queued_only[0].steer_id, "q1");
        assert_eq!(queued_only[0].delivery, Delivery::Queue);

        // Same id, same text, same delivery: idempotent.
        let again = enqueue_with_delivery(
            &conn,
            "/p",
            Some("t1"),
            "run-1",
            "q1",
            "queued delivery",
            Delivery::Queue,
            3,
        )
        .unwrap();
        assert!(!again.inserted);
        // Same id and text but a different delivery mode is a conflict: the
        // stored row is never mutated by a repeat admission.
        let err = enqueue_with_delivery(
            &conn,
            "/p",
            Some("t1"),
            "run-1",
            "q1",
            "queued delivery",
            Delivery::Steer,
            4,
        )
        .unwrap_err();
        assert!(err.contains("different delivery"), "{err}");
        let err =
            enqueue(&conn, "/p", Some("t1"), "run-1", "q1", "queued delivery", 5).unwrap_err();
        assert!(err.contains("different delivery"), "{err}");
    }

    fn planned(id: &str, delivery: Delivery, message: &str) -> DurableSteer {
        DurableSteer {
            mailbox_id: format!("mbox-{id}"),
            project_dir: "/p".to_string(),
            thread_id: Some("t1".to_string()),
            session_id: "run-1".to_string(),
            steer_id: id.to_string(),
            message: message.to_string(),
            delivery,
            state: STATE_PENDING.to_string(),
            created_at_ms: 1,
        }
    }

    fn plan_ids(pending: &[DurableSteer]) -> Vec<String> {
        plan_delivery(pending)
            .into_iter()
            .map(|steer| steer.steer_id.clone())
            .collect()
    }

    #[test]
    fn plan_orders_steered_items_first_in_fifo_order() {
        // Admission order interleaves the modes; delivery does not.
        let pending = vec![
            planned("q1", Delivery::Queue, "first queued"),
            planned("s1", Delivery::Steer, "first steered"),
            planned("q2", Delivery::Queue, "second queued"),
            planned("s2", Delivery::Steer, "second steered"),
        ];
        assert_eq!(plan_ids(&pending), vec!["s1", "s2", "q1"]);
    }

    #[test]
    fn plan_promotes_at_most_one_queued_item() {
        let pending = vec![
            planned("q1", Delivery::Queue, "first queued"),
            planned("q2", Delivery::Queue, "second queued"),
            planned("q3", Delivery::Queue, "third queued"),
        ];
        assert_eq!(plan_ids(&pending), vec!["q1"]);

        // With steers present the single queued promotion still comes last.
        let pending = vec![
            planned("s1", Delivery::Steer, "steered"),
            planned("q1", Delivery::Queue, "first queued"),
            planned("q2", Delivery::Queue, "second queued"),
        ];
        assert_eq!(plan_ids(&pending), vec!["s1", "q1"]);
    }

    #[test]
    fn plan_never_reorders_across_a_move_marker() {
        let pending = vec![
            planned("q1", Delivery::Queue, "first queued"),
            planned("s1", Delivery::Steer, "fix the test"),
            planned("m1", Delivery::Steer, "move to the other branch"),
            planned("s2", Delivery::Steer, "after the move"),
            planned("q2", Delivery::Queue, "second queued"),
        ];
        // The marker ends the considered prefix: s2 (steered, but admitted
        // after the move) is not pulled into this plan, and neither is q2.
        assert_eq!(plan_ids(&pending), vec!["s1", "m1", "q1"]);
        assert!(planned("m1", Delivery::Steer, "move to the other branch").is_move_marker());
        assert!(!planned("s2", Delivery::Steer, "after the move").is_move_marker());

        // A queued "move …" message is an ordinary queued prompt, not a
        // barrier: the steered item still goes first and it can promote.
        let pending = vec![
            planned("q1", Delivery::Queue, "move later"),
            planned("s1", Delivery::Steer, "now"),
        ];
        assert_eq!(plan_ids(&pending), vec!["s1", "q1"]);
    }

    #[test]
    fn plan_of_no_pending_items_is_empty() {
        let pending: Vec<DurableSteer> = Vec::new();
        assert!(plan_delivery(&pending).is_empty());
        assert_eq!(plan_ids(&pending), Vec::<String>::new());
    }
}
