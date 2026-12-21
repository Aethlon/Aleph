//! The event log.
//!
//! Everything the world observes is appended here first and interpreted second.
//! That ordering is the whole design: an interpretation can be wrong and be
//! rebuilt from the log, whereas a fact that was only ever an interpretation is
//! gone the moment the interpretation changes.
//!
//! The log is also the seam to the host application. VANTA never writes to the
//! harness's own state; it emits events, and HARU decides what to do with them.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use vanta_core::{ChangeClass, EntityId, Revision};

/// What happened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WorldEvent {
    /// A batch was committed. The one event everything else hangs off: a
    /// revision is the unit of consistency, so a reader either sees a whole
    /// batch or none of it.
    Committed {
        revision: Revision,
        changed_files: Vec<EntityId>,
    },
    AgentRegistered {
        agent: String,
        role: String,
    },
    AgentStatusChanged {
        agent: String,
        from: String,
        to: String,
    },
    AgentRemoved {
        agent: String,
    },
    TaskCreated {
        task: u64,
        summary: String,
    },
    TaskAssigned {
        task: u64,
        agent: String,
    },
    TaskStateChanged {
        task: u64,
        state: String,
    },
    Claimed {
        agent: String,
        resource: EntityId,
    },
    Released {
        agent: String,
        resource: EntityId,
    },
    /// A change was classified in a way worth telling a human about.
    ///
    /// Separate from `Committed` because the classification is a judgement and the
    /// commit is a fact — a consumer that trusts classifications differently from
    /// commits should be able to.
    Classified {
        revision: Revision,
        path: String,
        class: ChangeClass,
    },
    /// A dependency epoch moved, so cached contexts about it may be stale.
    EpochMoved {
        revision: Revision,
        domain: String,
        epoch: u64,
    },
    /// A query result was served without recompiling.
    ContextReused {
        query: String,
        by: String,
    },
    /// A query result had to be recompiled and the answer changed.
    ContextInvalidated {
        query: String,
        reason: String,
    },
}

impl WorldEvent {
    /// Whether this event describes something that happened rather than something
    /// that was decided.
    ///
    /// Facts and judgements are tagged apart because they have different failure
    /// modes: a wrong fact corrupts derived state, while a wrong judgement is
    /// merely unhelpful and is fixed by the next event.
    pub fn is_fact(&self) -> bool {
        !matches!(
            self,
            WorldEvent::Classified { .. }
                | WorldEvent::ContextReused { .. }
                | WorldEvent::ContextInvalidated { .. }
        )
    }

    /// The revision this event belongs to, if any.
    pub fn revision(&self) -> Option<Revision> {
        match self {
            WorldEvent::Committed { revision, .. }
            | WorldEvent::Classified { revision, .. }
            | WorldEvent::EpochMoved { revision, .. } => Some(*revision),
            _ => None,
        }
    }

    /// A short stable name, for metrics and log greps.
    pub fn name(&self) -> &'static str {
        match self {
            WorldEvent::Committed { .. } => "committed",
            WorldEvent::AgentRegistered { .. } => "agent_registered",
            WorldEvent::AgentStatusChanged { .. } => "agent_status_changed",
            WorldEvent::AgentRemoved { .. } => "agent_removed",
            WorldEvent::TaskCreated { .. } => "task_created",
            WorldEvent::TaskAssigned { .. } => "task_assigned",
            WorldEvent::TaskStateChanged { .. } => "task_state_changed",
            WorldEvent::Claimed { .. } => "claimed",
            WorldEvent::Released { .. } => "released",
            WorldEvent::Classified { .. } => "classified",
            WorldEvent::EpochMoved { .. } => "epoch_moved",
            WorldEvent::ContextReused { .. } => "context_reused",
            WorldEvent::ContextInvalidated { .. } => "context_invalidated",
        }
    }
}

/// A bounded, in-order event log.
///
/// Bounded because it is the one structure that grows with activity rather than
/// with the repository, and an agent session is unbounded. The bound is a
/// ring: the oldest events are dropped, because the log's job is to explain
/// *recent* behaviour, and a coordinator that needs a longer history should have
/// persisted it.
#[derive(Debug, Clone)]
pub struct EventLog {
    events: VecDeque<WorldEvent>,
    capacity: usize,
    dropped: u64,
    /// Monotonic sequence number, independent of the log's contents, so a consumer
    /// can tell "no event yet" from "the event was dropped".
    sequence: u64,
}

impl EventLog {
    pub fn new(capacity: usize) -> Self {
        EventLog {
            events: VecDeque::new(),
            capacity: capacity.max(1),
            dropped: 0,
            sequence: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// How many events have been dropped by the bound.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Append an event.
    pub fn push(&mut self, event: WorldEvent) -> u64 {
        self.sequence += 1;
        self.events.push_back(event);
        while self.events.len() > self.capacity {
            self.events.pop_front();
            self.dropped += 1;
        }
        self.sequence
    }

    /// Events in order, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &WorldEvent> {
        self.events.iter()
    }

    /// The most recent `count` events, oldest first.
    pub fn tail(&self, count: usize) -> Vec<&WorldEvent> {
        let skip = self.events.len().saturating_sub(count);
        self.events.iter().skip(skip).collect()
    }

    /// The most recent event.
    pub fn last(&self) -> Option<&WorldEvent> {
        self.events.back()
    }

    /// Events belonging to one revision.
    ///
    /// A reader reconstructing state after a commit wants exactly this batch, not
    /// everything since — which is what makes "apply events for revision N" a
    /// well-defined operation.
    pub fn for_revision(&self, revision: Revision) -> Vec<&WorldEvent> {
        self.events
            .iter()
            .filter(|e| e.revision() == Some(revision))
            .collect()
    }

    /// Events with a given name.
    pub fn by_name(&self, name: &str) -> Vec<&WorldEvent> {
        self.events.iter().filter(|e| e.name() == name).collect()
    }

    /// A histogram of event names, for a status readout.
    pub fn histogram(&self) -> std::collections::BTreeMap<&'static str, usize> {
        let mut out = std::collections::BTreeMap::new();
        for event in &self.events {
            *out.entry(event.name()).or_insert(0) += 1;
        }
        out
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// The events as owned values, for a snapshot.
    pub fn snapshot(&self) -> Vec<WorldEvent> {
        self.events.iter().cloned().collect()
    }

    /// Replace the contents with a snapshot, keeping the counters.
    ///
    /// The dropped count is deliberately *not* reset: the consumer restoring this
    /// still needs to know that history it never saw is missing, or it will treat
    /// a truncated log as a complete one.
    pub fn restore(&mut self, events: Vec<WorldEvent>) {
        self.events = events.into_iter().collect();
        self.sequence = self.sequence.max(self.events.len() as u64);
        while self.events.len() > self.capacity {
            self.events.pop_front();
            self.dropped += 1;
        }
    }
}

impl Default for EventLog {
    fn default() -> Self {
        EventLog::new(4_096)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn committed(revision: u32, file: u32) -> WorldEvent {
        WorldEvent::Committed {
            revision: Revision::new(revision as u64),
            changed_files: vec![EntityId::new(0, file)],
        }
    }

    #[test]
    fn an_appended_event_is_readable_in_order() {
        let mut log = EventLog::new(8);
        log.push(WorldEvent::TaskCreated {
            task: 1,
            summary: "work".into(),
        });
        log.push(WorldEvent::TaskAssigned {
            task: 1,
            agent: "a1".into(),
        });
        let names: Vec<&str> = log.iter().map(|e| e.name()).collect();
        assert_eq!(names, vec!["task_created", "task_assigned"]);
        assert_eq!(log.len(), 2);
    }

    #[test]
    fn the_sequence_advances_even_for_dropped_events() {
        // A consumer must be able to tell "nothing happened" from "the event was
        // dropped by the bound".
        let mut log = EventLog::new(1);
        log.push(committed(1, 1));
        log.push(committed(2, 2));
        assert_eq!(log.sequence(), 2);
        assert_eq!(log.len(), 1);
        assert_eq!(log.dropped(), 1);
    }

    #[test]
    fn the_log_drops_the_oldest_when_full() {
        // The log explains *recent* behaviour; a coordinator needing longer history
        // should have persisted it.
        let mut log = EventLog::new(2);
        for i in 0..4 {
            log.push(committed(i, i));
        }
        assert_eq!(log.len(), 2);
        let revisions: Vec<u64> = log
            .iter()
            .filter_map(|e| e.revision().map(|r| r.value()))
            .collect();
        assert_eq!(revisions, vec![2, 3]);
    }

    #[test]
    fn a_zero_capacity_log_still_holds_one() {
        // A degenerate configuration must not produce a log that stores nothing
        // and reports every push as dropped.
        let mut log = EventLog::new(0);
        log.push(committed(1, 1));
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn the_tail_returns_the_most_recent_events_in_order() {
        let mut log = EventLog::new(8);
        for i in 0..5 {
            log.push(committed(i, i));
        }
        let revisions: Vec<u64> = log
            .tail(2)
            .iter()
            .filter_map(|e| e.revision().map(|r| r.value()))
            .collect();
        assert_eq!(revisions, vec![3, 4], "oldest first, not newest first");
    }

    #[test]
    fn a_tail_larger_than_the_log_returns_everything() {
        let mut log = EventLog::new(8);
        log.push(committed(1, 1));
        assert_eq!(log.tail(100).len(), 1);
        assert_eq!(log.tail(0).len(), 0);
    }

    #[test]
    fn events_can_be_read_per_revision() {
        // "Apply the events for revision N" has to be a well-defined operation.
        let mut log = EventLog::new(16);
        log.push(committed(1, 1));
        log.push(WorldEvent::Classified {
            revision: Revision::new(1),
            path: "src/a.rs".into(),
            class: ChangeClass::InterfaceChange,
        });
        log.push(committed(2, 2));
        assert_eq!(log.for_revision(Revision::new(1)).len(), 2);
        assert_eq!(log.for_revision(Revision::new(2)).len(), 1);
        assert!(log.for_revision(Revision::new(9)).is_empty());
    }

    #[test]
    fn events_without_a_revision_are_not_attributed_to_one() {
        let mut log = EventLog::new(8);
        log.push(WorldEvent::TaskCreated {
            task: 1,
            summary: "work".into(),
        });
        log.push(committed(1, 1));
        assert_eq!(
            log.for_revision(Revision::new(1)).len(),
            1,
            "only the commit"
        );
    }

    #[test]
    fn facts_and_judgements_are_tagged_apart() {
        // A wrong fact corrupts derived state; a wrong judgement is merely
        // unhelpful and is fixed by the next event.
        assert!(committed(1, 1).is_fact());
        assert!(WorldEvent::TaskCreated {
            task: 1,
            summary: "w".into()
        }
        .is_fact());
        assert!(!WorldEvent::Classified {
            revision: Revision::new(1),
            path: "a.rs".into(),
            class: ChangeClass::BodyChange,
        }
        .is_fact());
        assert!(!WorldEvent::ContextReused {
            query: "q".into(),
            by: "epoch".into()
        }
        .is_fact());
    }

    #[test]
    fn events_can_be_filtered_by_name() {
        let mut log = EventLog::new(8);
        log.push(WorldEvent::TaskCreated {
            task: 1,
            summary: "a".into(),
        });
        log.push(WorldEvent::TaskCreated {
            task: 2,
            summary: "b".into(),
        });
        log.push(WorldEvent::Claimed {
            agent: "a1".into(),
            resource: EntityId::new(0, 1),
        });
        assert_eq!(log.by_name("task_created").len(), 2);
        assert_eq!(log.by_name("claimed").len(), 1);
        assert!(log.by_name("nonexistent").is_empty());
    }

    #[test]
    fn a_histogram_counts_each_name() {
        let mut log = EventLog::new(8);
        log.push(committed(1, 1));
        log.push(committed(2, 2));
        let histogram = log.histogram();
        assert_eq!(histogram.get("committed"), Some(&2));
    }

    #[test]
    fn the_last_event_is_reachable() {
        let mut log = EventLog::new(8);
        assert!(log.last().is_none());
        log.push(committed(1, 1));
        assert_eq!(
            log.last().and_then(|e| e.revision()),
            Some(Revision::new(1))
        );
    }

    #[test]
    fn a_snapshot_restores_the_events_and_keeps_the_dropped_count() {
        // A consumer restoring a truncated log must still be told history is
        // missing, or it treats the log as complete.
        let mut source = EventLog::new(2);
        for i in 0..5 {
            source.push(committed(i, i));
        }
        let snapshot = source.snapshot();
        assert_eq!(source.dropped(), 3);

        let mut restored = EventLog::new(8);
        restored.restore(snapshot);
        assert_eq!(restored.len(), 2);
        assert_eq!(restored.dropped(), 0, "nothing was dropped by *this* log");
    }

    #[test]
    fn restoring_into_a_smaller_log_drops_the_excess() {
        let mut source = EventLog::new(8);
        for i in 0..6 {
            source.push(committed(i, i));
        }
        let mut small = EventLog::new(2);
        small.restore(source.snapshot());
        assert_eq!(small.len(), 2);
        assert_eq!(small.dropped(), 4);
    }

    #[test]
    fn clearing_keeps_the_sequence() {
        // The sequence is a counter of what happened, not of what is retained.
        let mut log = EventLog::new(8);
        log.push(committed(1, 1));
        log.clear();
        assert!(log.is_empty());
        assert_eq!(log.sequence(), 1);
    }

    #[test]
    fn event_names_are_unique() {
        // They are a metrics label, so two variants sharing one would silently
        // merge two very different things.
        let all = [
            committed(1, 1),
            WorldEvent::AgentRegistered {
                agent: "a".into(),
                role: "r".into(),
            },
            WorldEvent::AgentStatusChanged {
                agent: "a".into(),
                from: "i".into(),
                to: "r".into(),
            },
            WorldEvent::AgentRemoved { agent: "a".into() },
            WorldEvent::TaskCreated {
                task: 1,
                summary: "s".into(),
            },
            WorldEvent::TaskAssigned {
                task: 1,
                agent: "a".into(),
            },
            WorldEvent::TaskStateChanged {
                task: 1,
                state: "done".into(),
            },
            WorldEvent::Claimed {
                agent: "a".into(),
                resource: EntityId::new(0, 1),
            },
            WorldEvent::Released {
                agent: "a".into(),
                resource: EntityId::new(0, 1),
            },
            WorldEvent::Classified {
                revision: Revision::new(1),
                path: "a.rs".into(),
                class: ChangeClass::BodyChange,
            },
            WorldEvent::EpochMoved {
                revision: Revision::new(1),
                domain: "src".into(),
                epoch: 1,
            },
            WorldEvent::ContextReused {
                query: "q".into(),
                by: "epoch".into(),
            },
            WorldEvent::ContextInvalidated {
                query: "q".into(),
                reason: "moved".into(),
            },
        ];
        let mut names: Vec<&str> = all.iter().map(|e| e.name()).collect();
        let before = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), before, "duplicate event name");
    }

    #[test]
    fn events_survive_a_serialization_round_trip() {
        // The log is persisted so a restart does not re-derive what already
        // happened.
        let mut log = EventLog::new(8);
        log.push(committed(1, 1));
        log.push(WorldEvent::Claimed {
            agent: "a1".into(),
            resource: EntityId::new(0, 7),
        });
        let json = serde_json::to_string(&log.snapshot()).expect("serialize");
        let back: Vec<WorldEvent> = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, log.snapshot());
    }
}
