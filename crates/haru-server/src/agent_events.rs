//! Multiplexed agent event streams for the headless daemon.
//!
//! One hub fans the existing per-task [`TaskEvent`] stream out to many
//! concurrent SSE clients:
//!
//! * per-agent streams (`GET /v1/agents/:id/events`) â€” only that agent's
//!   events, optionally restricted to a set of kinds;
//! * one global stream (`GET /v1/events`) â€” every agent's events, with the
//!   same optional `agent` / `kind` filters.
//!
//! This module deliberately reuses [`TaskEvent`] instead of inventing a
//! second event type: the payload a client sees on the multiplexed streams
//! is the same `{seq, kind, message, at_ms}` object the per-task stream
//! emits, wrapped in an envelope that adds `agent_id` and a hub-assigned
//! `global_seq`:
//!
//! ```json
//! {"agent_id":"task-1","task_id":"task-1","global_seq":42,"seq":7,"kind":"turn","message":"...","at_ms":123}
//! ```
//!
//! `agent_id` is the envelope key the publisher used. Durable-store
//! (bridge) events are keyed by task id; registry publishes may key by
//! agent profile id and set `task_id` for cross-key dedup. Per-agent
//! HTTP subscriptions resolve a profile id to
//! `{profile_id} âˆª linked task ids`, so either keying reaches the
//! right subscriber and nothing else does.
//!
//! Cursor semantics: on the multiplexed streams the SSE `id:` field (and
//! therefore `Last-Event-ID` on reconnect) is the hub `global_seq`, which
//! is monotonic across all agents. The per-agent `seq` from the task event
//! is preserved inside the payload. The legacy `/v1/tasks/:id/events`
//! route is unchanged and keeps using the per-agent `seq` as its cursor.
//!
//! Replay is served from a bounded per-agent ring held by the hub. The hub
//! ring is seeded from the durable task event store (the bounded rings on
//! `TaskRecord`, which are persisted to `tasks.json`) by
//! [`AgentEventHub::subscribe_from_tasks`] /
//! [`AgentEventHub::seed_from_tasks`], and kept live either by direct
//! [`AgentEventHub::publish`] calls from the registry/emit path or by the
//! poll bridge ([`AgentEventHub::poll_and_forward`]), which forwards new
//! durable-store events. Ingest is deduplicated by per-agent `seq`, so
//! publishing directly *and* polling never double-delivers an event.
//!
//! Backpressure: [`AgentEventHub::publish`] never blocks. Each subscriber
//! owns a bounded `mpsc` channel; when it is full the event is dropped for
//! that subscriber only and a single `lagged` marker (reporting how many
//! events were dropped) is queued ahead of the next successfully delivered
//! event. The scheduler / emit path is never slowed by a slow client, and
//! other clients are unaffected. Dropped events usually remain in the
//! replay ring, so a reconnecting client replays them instead of losing
//! them silently; if the ring itself has evicted past the client's cursor
//! a `resync` marker is sent first and the client must refetch snapshots.
//!
//! Disconnect cleanup: dropping a [`Subscription`] (which happens when the
//! SSE stream is dropped) unregisters the client from the hub immediately.
//!
//! Authorization stays with the HTTP handlers in this module (the daemon
//! bearer token, accepted as `?token=` on these SSE routes like the other
//! event routes). The filter isolation here is a routing guarantee â€” an
//! agent-scoped subscription can never receive another agent's events â€”
//! not a per-agent credential boundary.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use futures::Stream;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::production;
use crate::{
    authorized_query_cfg, lock_tasks, unauthorized, AppState, AuthQuery, TaskEvent, TaskStore,
};

/// Default per-subscriber live buffer. Past this, a slow client lags
/// (see the module docs) instead of blocking publishers.
pub(crate) const DEFAULT_PER_CLIENT_CAPACITY: usize = 256;
/// Default retained replay events per agent.
pub(crate) const DEFAULT_PER_AGENT_REPLAY_CAPACITY: usize = 1_024;
/// Default idle heartbeat interval for multiplexed SSE streams. Matches
/// the existing per-task stream keep-alive.
pub(crate) const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
/// Default interval for the durable-store poll bridge.
pub(crate) const DEFAULT_BRIDGE_POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub(crate) struct AgentEventHubConfig {
    pub per_client_capacity: usize,
    pub per_agent_replay_capacity: usize,
    pub heartbeat_interval: Duration,
    pub bridge_poll_interval: Duration,
}

impl Default for AgentEventHubConfig {
    fn default() -> Self {
        Self {
            per_client_capacity: DEFAULT_PER_CLIENT_CAPACITY,
            per_agent_replay_capacity: DEFAULT_PER_AGENT_REPLAY_CAPACITY,
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
            bridge_poll_interval: DEFAULT_BRIDGE_POLL_INTERVAL,
        }
    }
}

impl AgentEventHubConfig {
    fn normalized(mut self) -> Self {
        self.per_client_capacity = self.per_client_capacity.max(1);
        self.per_agent_replay_capacity = self.per_agent_replay_capacity.max(1);
        if self.heartbeat_interval.is_zero() {
            self.heartbeat_interval = DEFAULT_HEARTBEAT_INTERVAL;
        }
        if self.bridge_poll_interval.is_zero() {
            self.bridge_poll_interval = DEFAULT_BRIDGE_POLL_INTERVAL;
        }
        self
    }
}

/// Which events a subscription receives. `agent_id: None` matches every
/// agent (the global stream); an empty `kinds` set matches every kind.
#[derive(Debug, Clone, Default)]
pub(crate) struct AgentEventFilter {
    pub agent_id: Option<String>,
    /// Additional accepted envelope keys. The HTTP handlers resolve a
    /// registry agent profile id to `{profile_id} âˆª linked task ids`
    /// and put the set here, so one subscription matches events keyed
    /// by either the profile id (direct registry publish) or a linked
    /// task id (durable-store bridge). Empty = fall back to `agent_id`.
    pub agent_ids: HashSet<String>,
    pub kinds: HashSet<String>,
}

impl AgentEventFilter {
    pub(crate) fn new(
        agent_id: Option<String>,
        kinds: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let agent_id = agent_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        let kinds = kinds
            .into_iter()
            .map(|kind| kind.into().trim().to_ascii_lowercase())
            .filter(|kind| !kind.is_empty())
            .collect();
        Self {
            agent_id,
            agent_ids: HashSet::new(),
            kinds,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn all() -> Self {
        Self::default()
    }

    pub(crate) fn for_agent(agent_id: impl Into<String>) -> Self {
        Self::new(Some(agent_id.into()), Vec::<String>::new())
    }

    pub(crate) fn matches(&self, event: &AgentEvent) -> bool {
        self.matches_parts(&event.agent_id, &event.event.kind)
    }

    /// The set of envelope keys this filter accepts; empty means the
    /// single `agent_id` (or every agent when that is also `None`).
    pub(crate) fn agent_keys(&self) -> HashSet<String> {
        if !self.agent_ids.is_empty() {
            let mut keys = self.agent_ids.clone();
            if let Some(id) = self.agent_id.as_deref() {
                keys.insert(id.to_string());
            }
            keys
        } else if let Some(id) = self.agent_id.as_deref() {
            HashSet::from([id.to_string()])
        } else {
            HashSet::new()
        }
    }

    pub(crate) fn matches_agent(&self, agent_id: &str) -> bool {
        if !self.agent_ids.is_empty() {
            self.agent_ids.contains(agent_id) || self.agent_id.as_deref() == Some(agent_id)
        } else if let Some(want) = self.agent_id.as_deref() {
            want == agent_id
        } else {
            true
        }
    }

    pub(crate) fn matches_parts(&self, agent_id: &str, kind: &str) -> bool {
        if !self.matches_agent(agent_id) {
            return false;
        }
        if self.kinds.is_empty() {
            return true;
        }
        self.kinds.contains(kind) || self.kinds.contains(&kind.to_ascii_lowercase())
    }
}

/// One task event on the multiplexed streams: the existing [`TaskEvent`]
/// payload plus routing metadata. Serialized flat so SSE clients see the
/// familiar task-event fields alongside `agent_id` / `global_seq`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct AgentEvent {
    /// Envelope key the publisher used: a registry agent profile id for
    /// direct publishes, or the task id for durable-store events.
    pub agent_id: String,
    /// Owning task when known (durable-store events always carry it;
    /// direct registry publishes may set it via `publish_with_task`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub global_seq: u64,
    #[serde(flatten)]
    pub event: TaskEvent,
}

impl AgentEvent {
    #[allow(dead_code)]
    pub(crate) fn kind(&self) -> &str {
        &self.event.kind
    }

    /// Per-agent sequence assigned by the task emit path.
    #[allow(dead_code)]
    pub(crate) fn seq(&self) -> u64 {
        self.event.seq
    }
}

/// Items delivered to a subscriber: real events interleaved with the two
/// control markers. Markers carry no SSE `id:`, so they never advance a
/// reconnecting client's `Last-Event-ID` cursor past undelivered events.
#[derive(Clone, Debug)]
pub(crate) enum HubItem {
    Event(AgentEvent),
    /// This subscriber dropped `dropped` events because its bounded
    /// buffer was full while it was not reading.
    Lagged {
        dropped: u64,
    },
    /// Replay could not honour `Last-Event-ID`: events between the
    /// client's cursor and the retained replay tail were evicted. The
    /// retained tail follows the marker; the client must refetch agent
    /// snapshots to fill the gap.
    Resync {
        reason: String,
    },
}

#[derive(Default)]
struct AgentReplay {
    events: VecDeque<AgentEvent>,
    /// Highest per-agent `seq` ingested into this ring. Ingest of a
    /// `seq` at or below this is a duplicate and is ignored.
    seeded_through_seq: u64,
}

struct ClientEntry {
    filter: AgentEventFilter,
    tx: mpsc::Sender<HubItem>,
    pending_dropped: u64,
}

#[derive(Default)]
struct HubState {
    /// Last assigned `global_seq` (0 = none yet).
    next_global_seq: u64,
    next_client_id: u64,
    clients: HashMap<u64, ClientEntry>,
    agents: HashMap<String, AgentReplay>,
    /// Highest ingested per-agent `seq` per durable task id, across
    /// envelope keys. Lets the same task event published under a
    /// registry profile id dedup against the bridge's task-id copy
    /// (and vice versa). Pruned back to task ids still present in the
    /// replay rings whenever it grows past a bound.
    task_cursors: HashMap<String, u64>,
}

struct HubInner {
    state: Mutex<HubState>,
    config: AgentEventHubConfig,
    bridge_started: AtomicBool,
}

fn lock_hub_state(state: &Mutex<HubState>) -> std::sync::MutexGuard<'_, HubState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The multiplexed event hub. Cheap to clone; put it in `AppState` and
/// share it between the registry (publisher) and the SSE routes
/// (subscribers).
#[derive(Clone)]
pub(crate) struct AgentEventHub {
    inner: Arc<HubInner>,
}

impl Default for AgentEventHub {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentEventHub {
    pub(crate) fn new() -> Self {
        Self::with_config(AgentEventHubConfig::default())
    }

    pub(crate) fn with_config(config: AgentEventHubConfig) -> Self {
        Self {
            inner: Arc::new(HubInner {
                state: Mutex::new(HubState::default()),
                config: config.normalized(),
                bridge_started: AtomicBool::new(false),
            }),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn config(&self) -> &AgentEventHubConfig {
        &self.inner.config
    }

    pub(crate) fn heartbeat_interval(&self) -> Duration {
        self.inner.config.heartbeat_interval
    }

    pub(crate) fn subscriber_count(&self) -> usize {
        lock_hub_state(&self.inner.state).clients.len()
    }

    /// Number of agents with a replay ring in the hub.
    #[allow(dead_code)]
    pub(crate) fn agent_count(&self) -> usize {
        lock_hub_state(&self.inner.state).agents.len()
    }

    pub(crate) fn has_agent(&self, agent_id: &str) -> bool {
        lock_hub_state(&self.inner.state)
            .agents
            .contains_key(agent_id)
    }

    /// Publish one task event for `agent_id`. Assigns the next
    /// `global_seq`, appends the event to the agent's bounded replay
    /// ring, and fans it out to matching subscribers without ever
    /// blocking: a full subscriber buffer drops the event for that
    /// subscriber (reported later via a `lagged` marker) and cannot
    /// slow the publisher or other subscribers.
    ///
    /// Publishing an event whose per-agent `seq` was already ingested
    /// (for example by both the emit path and the poll bridge) is a
    /// no-op that returns the already-delivered envelope, so the same
    /// event is never delivered twice.
    pub(crate) fn publish(&self, agent_id: impl Into<String>, event: TaskEvent) -> AgentEvent {
        self.publish_with_task(agent_id, None, event)
    }

    /// Publish an event that also names its owning task. When
    /// `task_id` is set, `(task_id, seq)` dedups across envelope keys:
    /// an event the durable-store bridge already delivered under the
    /// task id is not delivered again under a registry profile id.
    pub(crate) fn publish_with_task(
        &self,
        agent_id: impl Into<String>,
        task_id: Option<String>,
        event: TaskEvent,
    ) -> AgentEvent {
        let agent_id = agent_id.into();
        let mut state = lock_hub_state(&self.inner.state);
        let (envelope, inserted) = Self::ingest_locked(
            &mut state,
            &agent_id,
            task_id.as_deref(),
            event,
            self.inner.config.per_agent_replay_capacity,
        );
        if inserted {
            Self::fanout_locked(&mut state, &envelope);
        }
        envelope
    }

    /// Alias using the registry vocabulary; identical to [`Self::publish`].
    #[allow(dead_code)]
    pub(crate) fn publish_agent_event(
        &self,
        agent_id: impl Into<String>,
        event: TaskEvent,
    ) -> AgentEvent {
        self.publish(agent_id, event)
    }

    /// Subscribe with `filter`, replaying retained events after
    /// `last_event_id` (a hub `global_seq`; `None` replays everything
    /// retained). The replay snapshot and the live registration happen
    /// under the same lock publishes take, so no event falls between
    /// replay and live delivery. If the cursor predates the retained
    /// tail, the replay starts with a `resync` marker instead of
    /// silently skipping the evicted events.
    pub(crate) fn subscribe(
        &self,
        filter: AgentEventFilter,
        last_event_id: Option<u64>,
    ) -> Subscription {
        let (tx, rx) = mpsc::channel(self.inner.config.per_client_capacity);
        let mut state = lock_hub_state(&self.inner.state);
        state.next_client_id += 1;
        let client_id = state.next_client_id;

        let mut matching: Vec<AgentEvent> = state
            .agents
            .iter()
            .filter(|(agent_id, _)| filter.matches_agent(agent_id))
            .flat_map(|(_, replay)| replay.events.iter())
            .filter(|event| filter.matches(event))
            .cloned()
            .collect();
        matching.sort_by_key(|event| event.global_seq);

        let mut replay: VecDeque<HubItem> = VecDeque::new();
        if let Some(last) = last_event_id {
            let oldest = matching.first().map(|event| event.global_seq);
            if production::resync_needed(oldest, Some(last)) {
                replay.push_back(HubItem::Resync {
                    reason: format!(
                        "events after global_seq {last} were evicted before {oldest:?}; \
                         refetch agent snapshots"
                    ),
                });
            }
        }
        for event in matching {
            if last_event_id.map_or(true, |last| event.global_seq > last) {
                replay.push_back(HubItem::Event(event));
            }
        }

        state.clients.insert(
            client_id,
            ClientEntry {
                filter,
                tx,
                pending_dropped: 0,
            },
        );
        Subscription {
            id: client_id,
            rx,
            replay,
            hub: Arc::clone(&self.inner),
            finish_after_replay: false,
        }
    }

    /// Subscribe to exactly one agent (all kinds unless `kinds` is
    /// non-empty). This subscription can never receive another agent's
    /// events.
    pub(crate) fn subscribe_agent(
        &self,
        agent_id: &str,
        kinds: Vec<String>,
        last_event_id: Option<u64>,
    ) -> Subscription {
        self.subscribe(
            AgentEventFilter::new(Some(agent_id.to_string()), kinds),
            last_event_id,
        )
    }

    /// Subscribe to every agent (the global stream).
    pub(crate) fn subscribe_all(
        &self,
        kinds: Vec<String>,
        last_event_id: Option<u64>,
    ) -> Subscription {
        self.subscribe(AgentEventFilter::new(None, kinds), last_event_id)
    }

    /// Seed the replay rings from the durable task event store: every
    /// retained task event for the agents `filter` selects (all kinds â€”
    /// kind filtering happens at replay/fanout time) that the hub has
    /// not ingested yet. Returns how many events were newly ingested.
    /// Seeding does not fan out to existing subscribers; use
    /// [`Self::poll_and_forward`] for the live bridge.
    pub(crate) fn seed_from_tasks(&self, tasks: &TaskStore, filter: &AgentEventFilter) -> usize {
        let keys = filter.agent_keys();
        let candidates = collect_task_events(
            tasks,
            if keys.is_empty() { None } else { Some(&keys) },
            None,
        );
        let mut state = lock_hub_state(&self.inner.state);
        let mut inserted = 0;
        for (agent_id, event) in candidates {
            let (_, was_inserted) = Self::ingest_locked(
                &mut state,
                &agent_id,
                Some(&agent_id),
                event,
                self.inner.config.per_agent_replay_capacity,
            );
            inserted += u64::from(was_inserted) as usize;
        }
        inserted
    }

    /// Seed from the durable store, then subscribe atomically. This is
    /// what the SSE handlers call: `Last-Event-ID` replay therefore
    /// works across a server restart for any event still in the durable
    /// task rings, not just events published since startup.
    pub(crate) fn subscribe_from_tasks(
        &self,
        tasks: &TaskStore,
        filter: AgentEventFilter,
        last_event_id: Option<u64>,
    ) -> Subscription {
        let _ = self.seed_from_tasks(tasks, &filter);
        self.subscribe(filter, last_event_id)
    }

    /// Forward every durable-store event the hub has not ingested yet
    /// to subscribers, returning how many were forwarded. This is the
    /// poll bridge that keeps live subscribers current without touching
    /// the task emit path; [`Self::ensure_bridge`] runs it on a timer.
    pub(crate) fn poll_and_forward(&self, tasks: &TaskStore) -> usize {
        // Cursors are keyed by durable task id (not envelope key), so an
        // event ingested under a registry profile id is not re-collected
        // here under its task id.
        let cursors: HashMap<String, u64> = {
            let state = lock_hub_state(&self.inner.state);
            state.task_cursors.clone()
        };
        let candidates = collect_task_events(tasks, None, Some(&cursors));
        if candidates.is_empty() {
            return 0;
        }
        let mut state = lock_hub_state(&self.inner.state);
        let mut forwarded = 0;
        for (agent_id, event) in candidates {
            let (envelope, inserted) = Self::ingest_locked(
                &mut state,
                &agent_id,
                Some(&agent_id),
                event,
                self.inner.config.per_agent_replay_capacity,
            );
            if inserted {
                // A concurrent direct publish may have ingested this
                // event first; `inserted` is false then and the event
                // was already fanned out exactly once.
                Self::fanout_locked(&mut state, &envelope);
                forwarded += 1;
            }
        }
        forwarded
    }

    /// Start the durable-store poll bridge once (idempotent). The bridge
    /// task owns a weak hub handle and exits when the hub is dropped.
    pub(crate) fn ensure_bridge(&self, tasks: TaskStore) {
        if self.inner.bridge_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let interval = self.inner.config.bridge_poll_interval;
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let Some(inner) = weak.upgrade() else { break };
                let hub = Self { inner };
                hub.poll_and_forward(&tasks);
            }
        });
    }

    /// Append `event` to the agent's replay ring under the hub lock.
    /// Returns the envelope and whether it was newly inserted (false
    /// for a duplicate `seq`, which returns the original envelope).
    /// Duplicates are detected first by `(task_id, seq)` across
    /// envelope keys, then by `seq` within this agent's ring.
    fn ingest_locked(
        state: &mut HubState,
        agent_id: &str,
        task_id: Option<&str>,
        event: TaskEvent,
        replay_capacity: usize,
    ) -> (AgentEvent, bool) {
        let seq = event.seq;
        let duplicate_envelope = |state: &HubState| -> Option<AgentEvent> {
            if seq == 0 {
                return None;
            }
            if let Some(task) = task_id {
                if seq <= state.task_cursors.get(task).copied().unwrap_or(0) {
                    for replay in state.agents.values() {
                        if let Some(existing) = replay.events.iter().rev().find(|existing| {
                            existing.event.seq == seq
                                && (existing.task_id.as_deref() == Some(task)
                                    || existing.agent_id == task)
                        }) {
                            return Some(existing.clone());
                        }
                    }
                    // Duplicate of an already-evicted event.
                    return Some(AgentEvent {
                        agent_id: agent_id.to_string(),
                        task_id: task_id.map(str::to_string),
                        global_seq: 0,
                        event: event.clone(),
                    });
                }
            }
            if let Some(replay) = state.agents.get(agent_id) {
                if seq <= replay.seeded_through_seq {
                    if let Some(existing) = replay
                        .events
                        .iter()
                        .rev()
                        .find(|existing| existing.event.seq == seq)
                    {
                        return Some(existing.clone());
                    }
                    return Some(AgentEvent {
                        agent_id: agent_id.to_string(),
                        task_id: task_id.map(str::to_string),
                        global_seq: 0,
                        event: event.clone(),
                    });
                }
            }
            None
        };
        if let Some(existing) = duplicate_envelope(state) {
            return (existing, false);
        }
        state.next_global_seq += 1;
        let envelope = AgentEvent {
            agent_id: agent_id.to_string(),
            task_id: task_id.map(str::to_string),
            global_seq: state.next_global_seq,
            event,
        };
        let replay = state.agents.entry(agent_id.to_string()).or_default();
        replay.events.push_back(envelope.clone());
        while replay.events.len() > replay_capacity {
            replay.events.pop_front();
        }
        if seq > replay.seeded_through_seq {
            replay.seeded_through_seq = seq;
        }
        if let Some(task) = task_id {
            let cursor = state.task_cursors.entry(task.to_string()).or_insert(0);
            if seq > *cursor {
                *cursor = seq;
            }
            if state.task_cursors.len() > 10_000 {
                // Bound the cross-key index: keep only tasks still
                // present in a replay ring.
                let live: HashSet<String> = state
                    .agents
                    .values()
                    .flat_map(|replay| {
                        replay.events.iter().map(|envelope| {
                            envelope
                                .task_id
                                .clone()
                                .unwrap_or_else(|| envelope.agent_id.clone())
                        })
                    })
                    .collect();
                state.task_cursors.retain(|task, _| live.contains(task));
            }
        }
        (envelope, true)
    }

    /// Non-blocking fan-out to matching subscribers. A full buffer
    /// drops the event for that client only and is counted; the count
    /// is reported in a `lagged` marker queued ahead of the next event
    /// that does fit. Closed receivers are unregistered.
    fn fanout_locked(state: &mut HubState, envelope: &AgentEvent) {
        let mut dead: Vec<u64> = Vec::new();
        for (client_id, client) in state.clients.iter_mut() {
            if !client.filter.matches(envelope) {
                continue;
            }
            if client.pending_dropped > 0 {
                match client.tx.try_send(HubItem::Lagged {
                    dropped: client.pending_dropped,
                }) {
                    Ok(()) => client.pending_dropped = 0,
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        client.pending_dropped += 1;
                        continue;
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        dead.push(*client_id);
                        continue;
                    }
                }
            }
            match client.tx.try_send(HubItem::Event(envelope.clone())) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    client.pending_dropped += 1;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    dead.push(*client_id);
                }
            }
        }
        for client_id in dead {
            state.clients.remove(&client_id);
        }
    }
}

/// Collect retained durable-store events whose per-agent `seq` exceeds
/// the hub cursor in `cursors` (keyed by task id; 0 for every task when
/// `None`), in `(at_ms, seq, agent_id)` order so cross-agent seeding
/// order is deterministic. Durable events are keyed by their task id;
/// only tasks whose id is in `task_keys` are collected when it is
/// `Some` (the handlers resolve a registry profile id to its linked
/// task ids plus the profile id itself).
fn collect_task_events(
    tasks: &TaskStore,
    task_keys: Option<&HashSet<String>>,
    cursors: Option<&HashMap<String, u64>>,
) -> Vec<(String, TaskEvent)> {
    let store = lock_tasks(tasks);
    let mut out: Vec<(String, TaskEvent)> = Vec::new();
    for (agent_id, task) in store.iter() {
        if task_keys.is_some_and(|keys| !keys.contains(agent_id)) {
            continue;
        }
        let cursor = cursors
            .and_then(|cursors| cursors.get(agent_id))
            .copied()
            .unwrap_or(0);
        for event in task.events.iter() {
            if event.seq > cursor {
                out.push((agent_id.clone(), event.clone()));
            }
        }
    }
    out.sort_by(|a, b| {
        a.1.at_ms
            .cmp(&b.1.at_ms)
            .then_with(|| a.1.seq.cmp(&b.1.seq))
            .then_with(|| a.0.cmp(&b.0))
    });
    out
}

/// One subscriber's view of the hub: replay items first, then the live
/// channel. Dropping the subscription unregisters it from the hub.
pub(crate) struct Subscription {
    id: u64,
    rx: mpsc::Receiver<HubItem>,
    replay: VecDeque<HubItem>,
    hub: Arc<HubInner>,
    finish_after_replay: bool,
}

impl Subscription {
    #[allow(dead_code)]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// End the stream once the replay snapshot is drained instead of
    /// following the live tail (used for already-terminal agents, like
    /// the per-task route ends after its `done` event).
    pub(crate) fn finish_after_replay(&mut self) {
        self.finish_after_replay = true;
    }

    pub(crate) async fn recv(&mut self) -> Option<HubItem> {
        if let Some(item) = self.replay.pop_front() {
            return Some(item);
        }
        if self.finish_after_replay {
            return None;
        }
        self.rx.recv().await
    }

    /// Non-blocking drain step: `None` means nothing is buffered right
    /// now (empty, or the hub retired this subscription).
    pub(crate) fn try_recv(&mut self) -> Option<HubItem> {
        if let Some(item) = self.replay.pop_front() {
            return Some(item);
        }
        self.rx.try_recv().ok()
    }

    /// Adapt to an axum SSE stream. When no item arrives within
    /// `heartbeat_interval` a `: heartbeat` comment is emitted so idle
    /// streams (and the proxies in front of them) stay alive; dropping
    /// the stream drops this subscription and unregisters the client.
    pub(crate) fn into_sse_stream(
        self,
        heartbeat_interval: Duration,
    ) -> impl Stream<Item = Result<Event, std::convert::Infallible>> + Send {
        let heartbeat_interval = if heartbeat_interval.is_zero() {
            DEFAULT_HEARTBEAT_INTERVAL
        } else {
            heartbeat_interval
        };
        futures::stream::unfold(self, move |mut sub| async move {
            loop {
                match tokio::time::timeout(heartbeat_interval, sub.recv()).await {
                    Ok(Some(item)) => return Some((Ok(to_sse(item)), sub)),
                    Ok(None) => return None,
                    Err(_) => return Some((Ok(heartbeat_sse()), sub)),
                }
            }
        })
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut state = lock_hub_state(&self.hub.state);
        state.clients.remove(&self.id);
    }
}

fn to_sse(item: HubItem) -> Event {
    match item {
        HubItem::Event(envelope) => {
            let kind = envelope.event.kind.clone();
            let global_seq = envelope.global_seq;
            Event::default()
                .event(kind)
                .id(global_seq.to_string())
                .json_data(envelope)
                .unwrap_or_else(|_| Event::default().data("{}"))
        }
        HubItem::Lagged { dropped } => Event::default()
            .event("lagged")
            .json_data(serde_json::json!({ "dropped": dropped }))
            .unwrap_or_else(|_| Event::default().data("{}")),
        HubItem::Resync { reason } => Event::default()
            .event("resync")
            .json_data(serde_json::json!({ "reason": reason }))
            .unwrap_or_else(|_| Event::default().data("{}")),
    }
}

fn heartbeat_sse() -> Event {
    Event::default().comment("heartbeat")
}

// ---------------------------------------------------------------------------
// HTTP layer. The routes themselves are registered in `main.rs`
// `build_router` (see the integration hunk reported with this slice):
//   GET /v1/events            -> events_stream
//   GET /v1/agents/:id/events -> agent_events_stream
// Both routes end in `/events`, so the existing request-timeout middleware
// exemption for SSE already covers them.
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub(crate) struct AgentEventsQuery {
    #[serde(default)]
    token: Option<String>,
    /// Global stream only: restrict to one agent.
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    /// Comma-separated kind filter (`kind` and `kinds` both accepted).
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    kinds: Option<String>,
    /// Fallback cursor when the client cannot set `Last-Event-ID`
    /// (the header wins when both are present).
    #[serde(default)]
    last_event_id: Option<String>,
}

impl AgentEventsQuery {
    fn auth_query(&self) -> AuthQuery {
        AuthQuery {
            token: self.token.clone(),
        }
    }

    fn filter(&self, agent_override: Option<&str>) -> AgentEventFilter {
        let agent_id = agent_override
            .map(str::to_string)
            .or_else(|| self.agent_id.clone().or_else(|| self.agent.clone()))
            .filter(|id| !id.trim().is_empty());
        let mut kinds: Vec<String> = Vec::new();
        for raw in [self.kind.as_deref(), self.kinds.as_deref()] {
            if let Some(raw) = raw {
                kinds.extend(
                    raw.split(',')
                        .map(str::trim)
                        .filter(|kind| !kind.is_empty())
                        .map(str::to_string),
                );
            }
        }
        AgentEventFilter::new(agent_id, kinds)
    }

    fn last_event_id(&self, headers: &HeaderMap) -> Option<u64> {
        headers
            .get("Last-Event-ID")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| production::parse_last_event_id(Some(value)))
            .or_else(|| production::parse_last_event_id(self.last_event_id.as_deref()))
    }
}

/// Resolve a stream key to every envelope key it may carry: the key
/// itself plus, for a registry agent profile, its linked task ids
/// (durable-store events are keyed by task id; direct registry
/// publishes may be keyed by profile id). An unlinked task id resolves
/// to just itself.
fn resolve_agent_keys(state: &AppState, id: &str) -> HashSet<String> {
    let mut keys: HashSet<String> = HashSet::from([id.to_string()]);
    keys.extend(state.agents.task_ids_for(id));
    keys
}

/// `GET /v1/events` â€” the multiplexed stream for every agent the caller
/// can see, optionally narrowed with `?agent=<id>&kind=status,turn`
/// (`<id>` may be a registry profile id or a task id). `Last-Event-ID`
/// resumes from the hub replay ring (seeded from the durable task
/// store), across restarts while the store survives.
pub(crate) async fn events_stream(
    State(state): State<AppState>,
    Query(query): Query<AgentEventsQuery>,
    headers: HeaderMap,
) -> Response {
    if !authorized_query_cfg(&headers, &query.auth_query(), &state.config) {
        return unauthorized();
    }
    state.agent_events.ensure_bridge(state.tasks.clone());
    let mut filter = query.filter(None);
    if let Some(agent_id) = filter.agent_id.clone() {
        filter.agent_ids = resolve_agent_keys(&state, &agent_id);
    }
    let last = query.last_event_id(&headers);
    let sub = state
        .agent_events
        .subscribe_from_tasks(&state.tasks, filter, last);
    let heartbeat = state.agent_events.heartbeat_interval();
    Sse::new(sub.into_sse_stream(heartbeat)).into_response()
}

/// `GET /v1/agents/:id/events` â€” one agent's stream; `:id` is a
/// registry agent profile id (`state.agents`) or a task id. `404` when
/// the id is unknown to the registry, the task store, and the hub. A
/// stream whose tasks are all terminal ends after its replayed tail; a
/// live agent's stream follows the live tail. Isolation is by resolved
/// key set: events keyed by the profile id or any linked task id are
/// delivered, nothing else.
pub(crate) async fn agent_events_stream(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<AgentEventsQuery>,
    headers: HeaderMap,
) -> Response {
    if !authorized_query_cfg(&headers, &query.auth_query(), &state.config) {
        return unauthorized();
    }
    state.agent_events.ensure_bridge(state.tasks.clone());
    let mut filter = query.filter(Some(&id));
    filter.agent_ids = resolve_agent_keys(&state, &id);
    let last = query.last_event_id(&headers);
    // Seed first so agents known only through durable task events are
    // recognised (and replayable) even before any bridge tick.
    let _ = state.agent_events.seed_from_tasks(&state.tasks, &filter);
    let profile_known = state.agents.get(&id).is_some();
    let (task_known, terminal) = {
        let store = lock_tasks(&state.tasks);
        if let Some(task) = store.get(&id) {
            (true, production::is_terminal(&task.view.status))
        } else {
            let linked = state.agents.task_ids_for(&id);
            let mut any = false;
            let mut all_terminal = true;
            for task_id in &linked {
                if let Some(task) = store.get(task_id) {
                    any = true;
                    if !production::is_terminal(&task.view.status) {
                        all_terminal = false;
                    }
                }
            }
            (any, any && all_terminal)
        }
    };
    let hub_known = filter
        .agent_keys()
        .iter()
        .any(|key| state.agent_events.has_agent(key));
    if !profile_known && !task_known && !hub_known {
        return (StatusCode::NOT_FOUND, "agent not found").into_response();
    }
    let mut sub = state.agent_events.subscribe(filter, last);
    if terminal {
        sub.finish_after_replay();
    }
    let heartbeat = state.agent_events.heartbeat_interval();
    Sse::new(sub.into_sse_stream(heartbeat)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{emit_task, TaskRecord, TaskView};
    use futures::StreamExt;
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicBool as TestAtomicBool;
    use tokio::sync::broadcast;

    fn ev(seq: u64, kind: &str, message: &str) -> TaskEvent {
        TaskEvent {
            seq,
            kind: kind.to_string(),
            message: message.to_string(),
            at_ms: (seq as i64) * 1_000,
        }
    }

    fn hub(per_client: usize, per_agent_replay: usize) -> AgentEventHub {
        AgentEventHub::with_config(AgentEventHubConfig {
            per_client_capacity: per_client,
            per_agent_replay_capacity: per_agent_replay,
            heartbeat_interval: Duration::from_millis(20),
            bridge_poll_interval: Duration::from_millis(10),
        })
    }

    async fn next_event(sub: &mut Subscription) -> AgentEvent {
        match sub.recv().await {
            Some(HubItem::Event(envelope)) => envelope,
            other => panic!("expected an event, got {other:?}"),
        }
    }

    fn task_store_with_task(id: &str) -> (TaskStore, Arc<TestAtomicBool>) {
        let (tx, _) = broadcast::channel(256);
        let cancel = Arc::new(TestAtomicBool::new(false));
        let view = TaskView {
            id: id.to_string(),
            kind: "pr".to_string(),
            status: "running".to_string(),
            goal: "review it".to_string(),
            dir: ".".to_string(),
            created_at_ms: 0,
            summary: None,
            error: None,
            artifact: None,
            turns: 0,
            tool_calls: 0,
            checkpoint: None,
            checkpoint_short: None,
            files_changed: 0,
            insertions: 0,
            deletions: 0,
            untracked_files: 0,
            verification: None,
        };
        let tasks: TaskStore = Arc::new(Mutex::new(HashMap::new()));
        lock_tasks(&tasks).insert(
            id.to_string(),
            TaskRecord {
                view,
                events: VecDeque::new(),
                event_cap: 100,
                tx,
                cancel: cancel.clone(),
            },
        );
        (tasks, cancel)
    }

    #[test]
    fn replay_honours_last_event_id_for_agent_and_global_streams() {
        // Synchronous replay assertions via try_recv keep this test
        // deterministic without timers.
        let hub = hub(16, 16);
        hub.publish("agent-a", ev(1, "status", "a1"));
        hub.publish("agent-b", ev(1, "status", "b1"));
        hub.publish("agent-a", ev(2, "turn", "a2"));

        // Fresh per-agent subscription replays that agent only, with
        // hub global_seq as the cursor and per-agent seq preserved.
        let mut sub_a = hub.subscribe_agent("agent-a", Vec::new(), None);
        let first = sub_a.try_recv().expect("replay a1");
        let HubItem::Event(first) = first else {
            panic!("expected event, got {first:?}");
        };
        assert_eq!(first.agent_id, "agent-a");
        assert_eq!(first.global_seq, 1);
        assert_eq!(first.seq(), 1);
        let second = sub_a.try_recv().expect("replay a2");
        let HubItem::Event(second) = second else {
            panic!("expected event, got {second:?}");
        };
        assert_eq!(second.global_seq, 3);
        assert_eq!(second.seq(), 2);
        assert!(sub_a.try_recv().is_none());

        // Global replay after cursor 2 yields only the third event.
        let mut global = hub.subscribe_all(Vec::new(), Some(2));
        let tail = global.try_recv().expect("global tail");
        let HubItem::Event(tail) = tail else {
            panic!("expected event, got {tail:?}");
        };
        assert_eq!((tail.agent_id.as_str(), tail.global_seq), ("agent-a", 3));
        assert!(global.try_recv().is_none());

        // A cursor at the head replays nothing.
        let mut head = hub.subscribe_all(Vec::new(), Some(3));
        assert!(head.try_recv().is_none());

        // Kind-filtered replay returns only matching kinds.
        let mut turns = hub.subscribe_all(vec!["turn".to_string()], None);
        let only_turn = turns.try_recv().expect("turn replay");
        let HubItem::Event(only_turn) = only_turn else {
            panic!("expected event, got {only_turn:?}");
        };
        assert_eq!(only_turn.kind(), "turn");
        assert!(turns.try_recv().is_none());
    }

    #[tokio::test]
    async fn filter_isolation_never_leaks_across_agents_or_kinds() {
        let hub = hub(16, 16);
        let mut a_status = hub.subscribe_agent("agent-a", vec!["status".to_string()], None);
        let mut global_turns = hub.subscribe_all(vec!["turn".to_string()], None);
        let mut only_b = hub.subscribe_agent("agent-b", Vec::new(), None);

        hub.publish("agent-a", ev(1, "status", "a status"));
        hub.publish("agent-b", ev(1, "status", "b status"));
        hub.publish("agent-a", ev(2, "turn", "a turn"));

        // Agent A + status kind: exactly the first event, nothing else.
        let got = next_event(&mut a_status).await;
        assert_eq!((got.agent_id.as_str(), got.kind()), ("agent-a", "status"));
        assert!(a_status.try_recv().is_none(), "foreign kind/agent leaked");

        // Global + turn kind: only agent A's turn.
        let got = next_event(&mut global_turns).await;
        assert_eq!(got.agent_id, "agent-a");
        assert_eq!(got.kind(), "turn");
        assert!(global_turns.try_recv().is_none());

        // Agent B: only its own event (its seq-1 status).
        let got = next_event(&mut only_b).await;
        assert_eq!((got.agent_id.as_str(), got.kind()), ("agent-b", "status"));
        assert!(
            only_b.try_recv().is_none(),
            "agent-a event leaked to agent-b"
        );

        // Filters with no match stay silent on later publishes too.
        hub.publish("agent-b", ev(2, "turn", "b turn"));
        assert!(a_status.try_recv().is_none());
        let got = next_event(&mut global_turns).await;
        assert_eq!(got.agent_id, "agent-b");
    }

    #[tokio::test]
    async fn lagged_client_reports_drops_and_publish_never_blocks() {
        let hub = hub(2, 64);
        let mut slow = hub.subscribe_all(Vec::new(), None);

        // Fill the 2-slot buffer and overflow it. Every publish returns
        // immediately; the scheduler is never the thing that waits.
        for seq in 1..=6u64 {
            hub.publish("agent-a", ev(seq, "turn", &format!("m{seq}")));
        }
        assert_eq!(hub.subscriber_count(), 1);

        // The two buffered events arrive first, in order.
        assert_eq!(next_event(&mut slow).await.seq(), 1);
        assert_eq!(next_event(&mut slow).await.seq(), 2);

        // The next successful delivery is preceded by the lag marker
        // reporting the four dropped events (seqs 3..6).
        hub.publish("agent-a", ev(7, "turn", "m7"));
        match slow.recv().await {
            Some(HubItem::Lagged { dropped }) => assert_eq!(dropped, 4),
            other => panic!("expected lagged marker, got {other:?}"),
        }
        assert_eq!(next_event(&mut slow).await.seq(), 7);
        assert!(slow.try_recv().is_none());

        // A healthy fast client on the same hub is unaffected by the
        // slow one lagging.
        let mut fast = hub.subscribe_all(Vec::new(), Some(7));
        hub.publish("agent-a", ev(8, "turn", "m8"));
        hub.publish("agent-a", ev(9, "turn", "m9"));
        assert_eq!(next_event(&mut fast).await.seq(), 8);
        assert_eq!(next_event(&mut fast).await.seq(), 9);
    }

    #[tokio::test]
    async fn disconnect_unregisters_the_client() {
        let hub = hub(16, 16);
        let first = hub.subscribe_all(Vec::new(), None);
        let second = hub.subscribe_agent("agent-a", Vec::new(), None);
        assert_eq!(hub.subscriber_count(), 2);

        drop(first);
        assert_eq!(hub.subscriber_count(), 1, "drop must unregister");

        // Publishing after a disconnect does not panic and still
        // reaches the remaining client.
        hub.publish("agent-a", ev(1, "status", "hello"));
        let mut second = second;
        assert_eq!(next_event(&mut second).await.event.message, "hello");
        assert_eq!(hub.subscriber_count(), 1);

        drop(second);
        assert_eq!(hub.subscriber_count(), 0);
        hub.publish("agent-a", ev(2, "status", "nobody listening"));
        assert_eq!(hub.subscriber_count(), 0);
    }

    #[tokio::test]
    async fn sse_stream_emits_heartbeat_when_idle_and_cleans_up_on_drop() {
        let hub = hub(16, 16);
        let sub = hub.subscribe_all(Vec::new(), None);
        assert_eq!(hub.subscriber_count(), 1);

        let mut stream = Box::pin(sub.into_sse_stream(Duration::from_millis(20)));
        let item = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("heartbeat within 2s")
            .expect("stream item")
            .expect("infallible item");
        assert!(
            format!("{item:?}").contains("heartbeat"),
            "idle stream must heartbeat, got {item:?}"
        );

        // A published event renders as its kind with a global_seq id.
        hub.publish("agent-a", ev(1, "status", "queued"));
        let item = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("event within 2s")
            .expect("stream item")
            .expect("infallible item");
        let rendered = format!("{item:?}");
        assert!(
            rendered.contains("status"),
            "event kind missing: {rendered}"
        );
        assert!(rendered.contains('1'), "global_seq id missing: {rendered}");

        // Dropping the SSE stream drops the subscription inside it.
        drop(stream);
        assert_eq!(hub.subscriber_count(), 0);
    }

    #[tokio::test]
    async fn resync_marker_when_cursor_fell_out_of_the_replay_ring() {
        let hub = hub(16, 3);
        for seq in 1..=5u64 {
            hub.publish("agent-a", ev(seq, "turn", &format!("m{seq}")));
        }
        // Ring retains global_seqs 3,4,5. A client at 1 missed seq 2.
        let mut sub = hub.subscribe_all(Vec::new(), Some(1));
        match sub.recv().await {
            Some(HubItem::Resync { reason }) => {
                assert!(reason.contains("refetch"), "{reason}");
            }
            other => panic!("expected resync marker, got {other:?}"),
        }
        for want_seq in 3..=5u64 {
            assert_eq!(next_event(&mut sub).await.seq(), want_seq);
        }
    }

    #[tokio::test]
    async fn durable_store_seeds_replay_and_poll_bridge_forwards_live() {
        let (tasks, _cancel) = task_store_with_task("task-1");
        emit_task(&tasks, "task-1", "status", "queued");
        emit_task(&tasks, "task-1", "turn", "step 1");

        let hub = hub(16, 16);
        let mut sub = hub.subscribe_from_tasks(&tasks, AgentEventFilter::for_agent("task-1"), None);
        assert_eq!(next_event(&mut sub).await.seq(), 1);
        assert_eq!(next_event(&mut sub).await.seq(), 2);
        assert!(sub.try_recv().is_none());

        // A new durable-store event is not delivered until forwarded;
        // the bridge forwards exactly that one event, exactly once.
        emit_task(&tasks, "task-1", "turn", "step 2");
        assert!(sub.try_recv().is_none(), "not forwarded yet");
        assert_eq!(hub.poll_and_forward(&tasks), 1);
        let live = next_event(&mut sub).await;
        assert_eq!((live.seq(), live.kind()), (3, "turn"));
        assert_eq!(hub.poll_and_forward(&tasks), 0, "second poll is a no-op");

        // Direct publish of the same per-agent seq dedups against the
        // bridge-ingested copy: no second delivery.
        let dup = hub.publish("task-1", ev(3, "turn", "step 2 duplicate"));
        assert_eq!(dup.global_seq, live.global_seq);
        assert!(sub.try_recv().is_none(), "duplicate seq delivered twice");

        // Finish-after-replay ends deterministically (terminal agents).
        let mut tail = hub.subscribe_from_tasks(
            &tasks,
            AgentEventFilter::for_agent("task-1"),
            Some(live.global_seq),
        );
        tail.finish_after_replay();
        assert!(tail.recv().await.is_none());
    }

    #[tokio::test]
    async fn profile_key_filter_matches_task_keyed_events_without_dupes() {
        let (tasks, _cancel) = task_store_with_task("task-1");
        emit_task(&tasks, "task-1", "status", "queued");
        let hub = hub(16, 16);

        // A registry profile subscription resolves to {profile, task}.
        let mut filter = AgentEventFilter::for_agent("profile-1");
        filter
            .agent_ids
            .extend(["profile-1".to_string(), "task-1".to_string()]);
        let mut sub = hub.subscribe_from_tasks(&tasks, filter, None);
        let seeded = next_event(&mut sub).await;
        assert_eq!(seeded.agent_id, "task-1");
        assert_eq!(seeded.task_id.as_deref(), Some("task-1"));

        // The bridge forwards the next durable event under task-1; the
        // profile subscription still receives it (no cross-agent leak:
        // an unlinked task's event would not match this filter).
        emit_task(&tasks, "task-1", "turn", "step");
        assert_eq!(hub.poll_and_forward(&tasks), 1);
        let bridged = next_event(&mut sub).await;
        assert_eq!(bridged.seq(), 2);

        // A direct registry publish of the same (task, seq) under the
        // profile id dedups against the bridged copy.
        let dup = hub.publish_with_task(
            "profile-1",
            Some("task-1".to_string()),
            ev(2, "turn", "step"),
        );
        assert_eq!(dup.global_seq, bridged.global_seq);
        assert!(sub.try_recv().is_none(), "cross-key duplicate delivered");

        // A genuinely new profile-keyed event does reach the filter.
        hub.publish_with_task(
            "profile-1",
            Some("task-1".to_string()),
            ev(3, "turn", "step 2"),
        );
        let direct = next_event(&mut sub).await;
        assert_eq!((direct.agent_id.as_str(), direct.seq()), ("profile-1", 3));
    }

    #[test]
    fn query_filters_parse_agent_and_comma_kinds() {
        let query = AgentEventsQuery {
            agent: Some(" agent-a ".to_string()),
            kind: Some("status, turn".to_string()),
            ..Default::default()
        };
        let filter = query.filter(None);
        assert_eq!(filter.agent_id.as_deref(), Some("agent-a"));
        assert!(filter.kinds.contains("status") && filter.kinds.contains("turn"));

        // The per-agent path parameter wins over any query agent.
        let filter = query.filter(Some("agent-b"));
        assert_eq!(filter.agent_id.as_deref(), Some("agent-b"));
    }
}
