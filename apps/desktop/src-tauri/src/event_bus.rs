//! Global in-process event bus.
//!
//! Every subsystem (harness, sub-agent runner, DAG executor, planflow, world
//! state, background jobs, workspace search) publishes here instead of calling
//! `app.emit` directly. The bus:
//!   1. broadcasts to in-process subscribers,
//!   2. re-broadcasts to the Tauri WebView,
//!   3. feeds the headless daemon's HTTP SSE endpoint,
//!   4. keeps a bounded ring buffer so late subscribers can replay.
//!
//! Anything published here reaches **both** the WebView and the daemon's SSE
//! stream. A subsystem that emits on the `AppHandle` itself is invisible to
//! every non-Tauri client, so new code must use [`publish`].
//!
//! # Event names
//!
//! The authoritative list lives in [`crate::events`] — a typed registry that
//! also owns the bus-name ? Tauri-name rewrite. Do not document names here;
//! add them there.
//!
//! In short, the bus carries the dotted `session.*` session protocol, the
//! legacy colon-separated `agent-stream:*` names, and the `swarm.*`, `world.*`,
//! `planflow.*` and `background.job.*` subsystem events. Infra events
//! (`lsp-*`, `indexing-*`) still go straight to the `AppHandle` and are
//! registered for name hygiene only.

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast;

use crate::events;

#[derive(Debug, Clone, Serialize)]
pub struct BusEvent {
    pub event: String,
    pub payload: serde_json::Value,
    pub seq: u64,
    pub ts_ms: u64,
}

const RING_CAPACITY: usize = 5000;

/// Append while keeping the ring at `capacity`, evicting the oldest event.
/// Extracted so the bound is testable without flooding the process-global bus.
fn push_bounded(ring: &mut VecDeque<BusEvent>, evt: BusEvent, capacity: usize) {
    ring.push_back(evt);
    while ring.len() > capacity {
        ring.pop_front();
    }
}

pub(crate) fn app_handle() -> Option<AppHandle> {
    BUS.lock().tauri_handle.clone()
}

struct BusState {
    tauri_handle: Option<AppHandle>,
    tx: broadcast::Sender<BusEvent>,
    ring: VecDeque<BusEvent>,
    seq: u64,
}

lazy_static! {
    static ref BUS: Mutex<BusState> = Mutex::new(BusState {
        tauri_handle: None,
        tx: broadcast::channel(1024).0,
        ring: VecDeque::with_capacity(RING_CAPACITY + 1),
        seq: 0,
    });
}

/// Called once from Tauri `setup` so the bus can relay to the WebView.
///
/// Also opens the durable control-event outbox and seeds the sequence from the
/// highest persisted ID, so a restart cannot reuse a `Last-Event-ID`.
pub fn init(app_handle: AppHandle) {
    let persisted = match crate::event_outbox::init(&app_handle) {
        Ok(max) => max,
        Err(e) => {
            tracing::warn!("event outbox unavailable: {e}");
            0
        }
    };
    let mut bus = BUS.lock();
    bus.tauri_handle = Some(app_handle);
    bus.seq = bus.seq.max(persisted);
}

/// Publish an event: broadcast to in-process subscribers (the daemon's SSE
/// endpoint) *and* re-broadcast to the Tauri WebView.
///
/// `event` is the canonical bus name from [`crate::events`]; the WebView name
/// is derived by [`events::to_tauri_name`], because Tauri event names may not
/// contain dots. The bus name is what lands in the ring buffer and on the wire,
/// so `Last-Event-ID` replay is keyed off it.
///
/// Prefer a registry constant (`publish_named(events::SESSION_FINISH, ..)`)
/// over a literal: a typo here compiles, and produces an event nobody listens
/// to.
pub fn publish(event: &str, payload: serde_json::Value) {
    let (evt, handle) = {
        let mut bus = BUS.lock();
        bus.seq += 1;
        let evt = BusEvent {
            event: event.to_string(),
            payload,
            seq: bus.seq,
            ts_ms: chrono::Utc::now().timestamp_millis() as u64,
        };
        // `broadcast::Sender::send` is non-blocking: a slow or absent
        // subscriber lags (and later replays from the ring/outbox) but never
        // holds up the publisher.
        let _ = bus.tx.send(evt.clone());
        push_bounded(&mut bus.ring, evt.clone(), RING_CAPACITY);
        // Hand off to the outbox writer before releasing the bus lock so the
        // writer observes events in `seq` order. This is a bounded
        // `try_send`, never SQLite on this thread.
        crate::event_outbox::record(&evt);
        (evt, bus.tauri_handle.clone())
    };

    if let Some(app) = handle {
        let mut wire = evt.payload.clone();
        if let Some(obj) = wire.as_object_mut() {
            // The WebView uses this cursor to replay events it missed while
            // reloading or disconnected. Existing consumers ignore extra keys.
            obj.insert("__haru_seq".to_string(), serde_json::json!(evt.seq));
            obj.insert("__haru_ts".to_string(), serde_json::json!(evt.ts_ms));
        }
        let _ = app.emit(&events::to_tauri_name(event), &wire);
    }
}

/// [`publish`] with the intent spelled out at the call site, for when the event
/// name comes from the [`crate::events`] registry.
///
/// Same behaviour as `publish`; the alias exists so registry-driven call
/// sites read as `publish_named(events::SESSION_FINISH, payload)` and stay
/// greppable against `events.rs`.
pub fn publish_named(event: &str, payload: serde_json::Value) {
    publish(event, payload)
}

/// Subscribe to all events published from now on.
pub fn subscribe() -> broadcast::Receiver<BusEvent> {
    BUS.lock().tx.subscribe()
}

/// Replay events with seq > `after` from the durable outbox and the recent
/// ring, newest-last, capped at [`crate::event_outbox::MAX_REPLAY`].
///
/// The outbox holds control events across restarts; the ring still holds the
/// volatile token deltas that are deliberately not persisted. Unioning them by
/// sequence gives a reconnecting client both the durable state transitions and
/// the recent prose it missed.
pub fn replay_after(after: u64) -> Vec<BusEvent> {
    replay_after_limit(after, crate::event_outbox::MAX_REPLAY)
}

/// [`replay_after`] with an explicit cap. When more than `limit` events are
/// available, the newest `limit` are returned so the caller is brought current
/// instead of receiving a very old page it cannot use.
pub fn replay_after_limit(after: u64, limit: usize) -> Vec<BusEvent> {
    let limit = limit.max(1);
    let mut merged: BTreeMap<u64, BusEvent> = crate::event_outbox::replay(after, limit)
        .into_iter()
        .map(|evt| (evt.seq, evt))
        .collect();
    {
        let bus = BUS.lock();
        for evt in bus.ring.iter().filter(|evt| evt.seq > after) {
            merged.insert(evt.seq, evt.clone());
        }
    }
    let mut all: Vec<BusEvent> = merged.into_values().collect();
    if all.len() > limit {
        all.drain(0..all.len() - limit);
    }
    all
}

/// Replay-then-tail in one atomic step: everything after `after` that is
/// already buffered, plus a live receiver for everything published from the
/// moment this call returns.
///
/// # Why this exists
///
/// [`replay_after`] followed by [`subscribe`] is two separate lock
/// acquisitions, and an event published between them lands in *neither*: the
/// ring snapshot is already taken, and the receiver does not exist yet. A
/// reconnecting SSE client therefore loses events exactly when it reconnects.
///
/// Holding the bus lock across both operations closes the window. Because
/// [`publish`] takes the same lock for the whole `tx.send` + `ring.push_back`
/// pair, the two cases are exhaustive and both are lossless:
///
/// * a publish that won the race first is already in the ring we snapshot, and
///   our receiver is created afterwards, so it is replayed exactly once;
/// * a publish that lost the race blocks on the lock until we have both the
///   snapshot and the receiver, so it is delivered live exactly once.
///
/// Returns the backlog in `seq` order. Pass the `seq` of the last event you
/// processed as `after` on the next call.
pub fn subscribe_from(after: u64) -> (Vec<BusEvent>, broadcast::Receiver<BusEvent>) {
    // Query the durable tail first. Anything published between this query and
    // the lock below is still in the ring, so the union remains lossless.
    let durable = crate::event_outbox::replay(after, crate::event_outbox::MAX_REPLAY);
    let bus = BUS.lock();
    let mut merged: BTreeMap<u64, BusEvent> =
        durable.into_iter().map(|evt| (evt.seq, evt)).collect();
    for evt in bus.ring.iter().filter(|evt| evt.seq > after) {
        merged.insert(evt.seq, evt.clone());
    }
    let live = bus.tx.subscribe();
    let mut backlog: Vec<BusEvent> = merged.into_values().collect();
    if backlog.len() > crate::event_outbox::MAX_REPLAY {
        backlog.drain(0..backlog.len() - crate::event_outbox::MAX_REPLAY);
    }
    (backlog, live)
}

/// Tauri bridge for replay after a window reload or a reconnect.
///
/// The WebView persists its last seen `__haru_seq` and asks for everything
/// after it. The cap is deliberately smaller than the remote SSE cap: this is
/// a UI catch-up call, not a history export.
#[tauri::command]
pub fn harness_bus_events_since(after: u64, limit: Option<usize>) -> Vec<BusEvent> {
    replay_after_limit(after, limit.unwrap_or(2_000))
}

/// Convenience for the bridge's first boot: the current high-water mark, so a
/// fresh window can choose to start live instead of replaying the whole log.
#[tauri::command]
pub fn harness_bus_latest_seq() -> u64 {
    crate::event_outbox::max_seq().max(BUS.lock().seq)
}

/// Convenience: publish a session-scoped event with the session_id injected.
pub fn session_event(session_id: &str, event: &str, mut payload: serde_json::Value) {
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("session_id".to_string(), serde_json::json!(session_id));
        obj.insert(
            "timestamp".to_string(),
            serde_json::json!(chrono::Utc::now().timestamp_millis()),
        );
    }
    publish(event, payload);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// BUS is process-global and the test harness runs tests in parallel, so
    /// every assertion here is scoped to a private name prefix.
    const TAG: &str = "test.event_bus";

    /// The ring is global and bounded: a flood test in one test can evict the
    /// events another test is replaying. Serialize this module's tests.
    static TEST_SERIAL: Mutex<()> = Mutex::new(());

    fn is_ours(evt: &BusEvent) -> bool {
        evt.event.starts_with(TAG)
    }

    #[test]
    fn the_ring_keeps_only_the_newest_events_up_to_its_capacity() {
        let mut ring = VecDeque::new();
        for seq in 1..=5 {
            push_bounded(
                &mut ring,
                BusEvent {
                    event: format!("{TAG}.ring"),
                    payload: serde_json::json!({}),
                    seq,
                    ts_ms: seq,
                },
                3,
            );
        }
        let seqs: Vec<u64> = ring.iter().map(|evt| evt.seq).collect();
        assert_eq!(seqs, vec![3, 4, 5], "oldest events are evicted first");
    }

    /// A subscriber that never reads must not block `publish`, and the ring
    /// must stay bounded no matter how much is published.
    #[test]
    fn a_slow_consumer_never_blocks_the_publisher_and_the_ring_stays_bounded() {
        let _serial = TEST_SERIAL.lock();
        // Deliberately never drained: after the broadcast capacity it lags.
        let _slow = subscribe();
        let started = Instant::now();
        for i in 0..(RING_CAPACITY as u64 + 512) {
            publish(&format!("{TAG}.flood{i}"), serde_json::json!({ "i": i }));
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "publish blocked on a slow consumer: {:?}",
            started.elapsed()
        );
        assert!(
            BUS.lock().ring.len() <= RING_CAPACITY,
            "ring grew past its bound"
        );
    }

    /// The defect: a consumer that replays to seq N and *then* subscribes can
    /// miss anything published in between. A reconnecting SSE client therefore
    /// loses events exactly when it reconnects.
    ///
    /// The discriminating assertion is the *gap* check below, not the
    /// end-to-end one. Replaying after a drop repairs the sequence, so a
    /// "did I eventually see everything?" assertion passes even against the
    /// broken two-call version. What the broken version cannot repair is the
    /// hole itself: an event that sits in the ring between the last replayed
    /// `seq` and the first live one, and is therefore on no stream at all.
    #[test]
    fn subscribe_from_leaves_no_gap_between_backlog_and_live() {
        let _serial = TEST_SERIAL.lock();
        const TOTAL: u64 = 600;

        let published = Arc::new(AtomicU64::new(0));
        let publisher = {
            let published = published.clone();
            std::thread::spawn(move || {
                for i in 0..TOTAL {
                    publish(&format!("{}.g{}", TAG, i), serde_json::json!({ "i": i }));
                    published.store(i + 1, Ordering::SeqCst);
                    if i % 7 == 0 {
                        std::thread::yield_now();
                    }
                }
            })
        };

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut checked_gaps = 0u64;

        while checked_gaps < TOTAL {
            assert!(
                Instant::now() < deadline,
                "only completed {} gap checks",
                checked_gaps
            );

            let cursor = BUS.lock().seq;
            let (backlog, mut live) = subscribe_from(cursor);

            let mut high_water = cursor;
            for evt in backlog.iter().filter(|e| is_ours(e)) {
                assert!(
                    evt.seq > cursor,
                    "replay returned seq {} <= cursor",
                    evt.seq
                );
                high_water = high_water.max(evt.seq);
            }

            // Guarantee this receiver has something to deliver, so the check
            // runs even when the publisher has nothing pending.
            publish(&format!("{}.gprobe", TAG), serde_json::json!({}));

            // Drain rather than sample: one recv leaves the queue primed to
            // lag on the next pass. The first tagged event is the one that must
            // be the immediate successor of the backlog.
            let mut first_live: Option<BusEvent> = None;
            while let Ok(evt) = live.try_recv() {
                if is_ours(&evt) && first_live.is_none() {
                    first_live = Some(evt);
                }
            }

            let first = match first_live {
                Some(evt) => evt,
                None => continue,
            };
            let stranded: Vec<u64> = replay_after(high_water)
                .into_iter()
                .filter(|e| is_ours(e) && e.seq < first.seq)
                .map(|e| e.seq)
                .collect();
            assert!(
                stranded.is_empty(),
                "events {:?} fall between replayed seq {} and first live seq {} \
                 - they were in the ring but on no stream at all",
                stranded,
                high_water,
                first.seq
            );
            checked_gaps += 1;
        }

        publisher.join().expect("publisher thread panicked");
    }

    /// End-to-end property: a consumer that repeatedly reconnects with
    /// [`subscribe_from`] observes every event exactly once, in publish order.
    ///
    /// Strictly weaker than `..._leaves_no_gap_...`. A later replay can repair
    /// a dropped event, so this test reports the defect as a stall against its
    /// deadline rather than as a precise failure - and it only catches a real
    /// loss if the race window happens to be hit. It is kept because the
    /// property is the one the daemon's SSE handler actually depends on.
    #[test]
    fn subscribe_from_reconnect_loses_no_events() {
        let _serial = TEST_SERIAL.lock();
        const TOTAL: u64 = 400;

        let published = Arc::new(AtomicU64::new(0));
        // Start from the current cursor: earlier tests publish under the same
        // TAG, and their payloads are not this test's.
        let start_seq = BUS.lock().seq;
        let publisher = {
            let published = published.clone();
            std::thread::spawn(move || {
                for i in 0..TOTAL {
                    publish(&format!("{}.re{}", TAG, i), serde_json::json!({ "i": i }));
                    published.store(i + 1, Ordering::SeqCst);
                    // Yield so the consumer genuinely interleaves with the
                    // publisher rather than draining a finished stream.
                    if i % 7 == 0 {
                        std::thread::yield_now();
                    }
                }
            })
        };

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut seen: Vec<u64> = Vec::with_capacity(TOTAL as usize);
        let mut last_seq = start_seq;

        'reconnect: while seen.len() < TOTAL as usize {
            assert!(
                Instant::now() < deadline,
                "subscribe_from dropped an event: only observed {} of {}",
                seen.len(),
                TOTAL
            );

            let (backlog, mut live) = subscribe_from(last_seq);

            for evt in backlog.iter().filter(|e| is_ours(e)) {
                assert!(
                    evt.seq > last_seq,
                    "replay returned seq {} at or before cursor {}",
                    evt.seq,
                    last_seq
                );
                last_seq = evt.seq;
                seen.push(evt.payload["i"].as_u64().expect("payload carries `i`"));
            }

            // Tail the live receiver. Going idle is the interesting case: the
            // receiver is dropped and the consumer re-enters through
            // `subscribe_from`, which is the reconnect under test.
            while seen.len() < TOTAL as usize {
                match live.try_recv() {
                    Ok(evt) => {
                        if !is_ours(&evt) {
                            continue;
                        }
                        assert!(
                            evt.seq > last_seq,
                            "out-of-order delivery: seq {} after cursor {}",
                            evt.seq,
                            last_seq
                        );
                        last_seq = evt.seq;
                        seen.push(evt.payload["i"].as_u64().expect("payload carries `i`"));
                    }
                    Err(broadcast::error::TryRecvError::Empty) => {
                        assert!(
                            Instant::now() < deadline,
                            "subscribe_from dropped an event: only observed {} of {}",
                            seen.len(),
                            TOTAL
                        );
                        std::thread::sleep(Duration::from_millis(1));
                        continue 'reconnect;
                    }
                    Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                    Err(broadcast::error::TryRecvError::Closed) => break 'reconnect,
                }
            }
        }

        publisher.join().expect("publisher thread panicked");

        let expected: Vec<u64> = (0..TOTAL).collect();
        assert_eq!(seen, expected, "events lost, duplicated or reordered");
    }

    /// `subscribe_from(0)` on a quiet bus must behave like the old
    /// `replay_after(0)` + `subscribe()` pair, since that is how existing
    /// callers migrate.
    #[test]
    fn subscribe_from_is_backward_compatible() {
        let _serial = TEST_SERIAL.lock();
        let name = format!("{}.compat", TAG);
        let before = BUS.lock().seq;
        publish(&name, serde_json::json!({ "hello": true }));
        let (backlog, _live) = subscribe_from(before);

        let ours: Vec<&BusEvent> = backlog.iter().filter(|e| is_ours(e)).collect();
        assert_eq!(ours.len(), 1, "expected exactly the event just published");
        assert_eq!(ours[0].event, name);
        assert_eq!(ours[0].payload["hello"], true);

        // `replay_after` keeps the same semantics on the same cursor.
        let replayed = replay_after(before);
        assert_eq!(replayed.iter().filter(|e| is_ours(e)).count(), 1);
    }

    /// Every bus name the bus can emit must survive the Tauri rewrite, and the
    /// registry guarantees the rewrite only touches dots.
    #[test]
    fn published_names_map_to_tauri_names() {
        let _serial = TEST_SERIAL.lock();
        for name in events::ALL {
            let tauri = events::to_tauri_name(name);
            assert!(
                !tauri.contains('.'),
                "Tauri event name still contains a dot: {}",
                tauri
            );
            assert!(!tauri.is_empty());
        }
        assert_eq!(
            events::to_tauri_name(events::HARU_SEARCH_HITS),
            "haru:search-hits"
        );
    }
}
