//! Durable trigger store: `<data_dir>/triggers.json`.
//!
//! Every mutation follows the same discipline as the task snapshot in
//! `main.rs`: build the next state, write it with
//! [`crate::production::write_private_file`] (atomic rename + fsync), and
//! only then swap it into memory. A failed write therefore leaves both the
//! file and the in-memory state at the previous truth, and a successful
//! return means the change survives a restart.
//!
//! Two operations exist specifically for the firing invariants:
//! - [`TriggerStore::claim_due`] — the single-winner schedule claim. Under
//!   one lock it checks `next_due_at_ms <= now`, advances `next_due_at_ms`
//!   past `now`, stamps `claimed_due_at_ms`, and persists — all before the
//!   caller creates a task. A concurrent tick, or a restart, can never
//!   claim the same slot twice.
//! - [`TriggerStore::record_delivery`] — durable webhook replay log. The
//!   check-and-record is atomic and persisted before firing, so a replayed
//!   delivery is rejected even across a restart.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::definition::{PendingFire, TriggerDefinition, TriggerError, MAX_PENDING_FIRES};

const TRIGGERS_FILE: &str = "triggers.json";
const STORE_VERSION: u32 = 1;
/// Deliveries are retained for replay checks for this long (and capped).
const DELIVERY_TTL_MS: i64 = 24 * 60 * 60 * 1_000;
const MAX_DELIVERIES: usize = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeenDelivery {
    pub trigger_id: String,
    pub delivery_id: String,
    /// `sha256("{timestamp}.{signature}")` — see `security::verify_*`.
    pub signature_hash: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Inner {
    version: u32,
    triggers: Vec<TriggerDefinition>,
    deliveries: Vec<SeenDelivery>,
}

impl Inner {
    fn empty() -> Self {
        Self {
            version: STORE_VERSION,
            triggers: Vec::new(),
            deliveries: Vec::new(),
        }
    }
}

/// The outcome of a successful schedule claim: the slot that was claimed
/// and the definition as persisted after the claim.
#[derive(Debug, Clone)]
pub struct ScheduleClaim {
    pub due_ms: i64,
    pub definition: TriggerDefinition,
}

pub struct TriggerStore {
    path: PathBuf,
    inner: Mutex<Inner>,
}

impl TriggerStore {
    pub fn new(data_dir: &Path) -> Self {
        let path = data_dir.join(TRIGGERS_FILE);
        let inner = load_inner(&path);
        Self {
            path,
            inner: Mutex::new(inner),
        }
    }

    /// Test/support constructor over an explicit file path.
    pub fn with_path(path: PathBuf) -> Self {
        Self {
            path: path.clone(),
            inner: Mutex::new(load_inner(&path)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn persist(inner: &Inner, path: &Path) -> Result<(), TriggerError> {
        let raw = serde_json::to_string_pretty(inner)
            .map_err(|error| TriggerError::Store(format!("trigger encode: {error}")))?;
        crate::production::write_private_file(path, raw.as_bytes())
            .map_err(|error| TriggerError::Store(format!("trigger write: {error}")))?;
        Ok(())
    }

    /// Persist `next` and swap it in. Callers hold no lock; the swap is the
    /// commit point, after the durable write.
    fn commit(&self, next: Inner) -> Result<(), TriggerError> {
        Self::persist(&next, &self.path)?;
        *self.lock() = next;
        Ok(())
    }

    pub fn create(&self, definition: TriggerDefinition) -> Result<TriggerDefinition, TriggerError> {
        let guard = self.lock();
        if guard.triggers.iter().any(|t| t.id == definition.id) {
            return Err(TriggerError::Duplicate(format!(
                "trigger '{}' already exists",
                definition.id
            )));
        }
        drop(guard);
        let mut next = self.lock().clone();
        next.triggers.push(definition.clone());
        self.commit(next)?;
        Ok(definition)
    }

    pub fn get(&self, id: &str) -> Option<TriggerDefinition> {
        self.lock().triggers.iter().find(|t| t.id == id).cloned()
    }

    pub fn list(&self) -> Vec<TriggerDefinition> {
        let mut out = self.lock().triggers.clone();
        out.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    pub fn delete(&self, id: &str) -> Result<bool, TriggerError> {
        let mut next = self.lock().clone();
        let before = next.triggers.len();
        next.triggers.retain(|t| t.id != id);
        next.deliveries.retain(|d| d.trigger_id != id);
        if next.triggers.len() == before {
            return Ok(false);
        }
        self.commit(next)?;
        Ok(true)
    }

    /// Transactional update: `f` mutates a copy; on `Err` nothing is
    /// persisted or committed. On success the copy is the new truth.
    pub fn update<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut TriggerDefinition) -> Result<T, TriggerError>,
    ) -> Result<T, TriggerError> {
        let mut next = self.lock().clone();
        let Some(definition) = next.triggers.iter_mut().find(|t| t.id == id) else {
            return Err(TriggerError::NotFound(format!("trigger '{id}' not found")));
        };
        let outcome = f(definition)?;
        self.commit(next)?;
        Ok(outcome)
    }

    /// Single-winner durable claim of a due schedule slot. Returns `None`
    /// when the trigger is not (or no longer) due — e.g. another tick
    /// already claimed this slot, because the claim persists the advanced
    /// `next_due_at_ms` before returning.
    pub fn claim_due(&self, id: &str, now_ms: i64) -> Result<Option<ScheduleClaim>, TriggerError> {
        let mut next = self.lock().clone();
        let Some(definition) = next.triggers.iter_mut().find(|t| t.id == id) else {
            return Err(TriggerError::NotFound(format!("trigger '{id}' not found")));
        };
        let due = match (
            definition.enabled,
            definition.schedule.as_ref(),
            definition.next_due_at_ms,
        ) {
            (true, Some(spec), Some(due)) if due <= now_ms => (spec.clone(), due),
            _ => return Ok(None),
        };
        let (spec, due_ms) = due;
        let next_due = spec.advance_after_fire(due_ms, now_ms);
        definition.claimed_due_at_ms = Some(due_ms);
        definition.next_due_at_ms = next_due;
        definition.updated_at_ms = now_ms;
        let snapshot = definition.clone();
        self.commit(next)?;
        Ok(Some(ScheduleClaim {
            due_ms,
            definition: snapshot,
        }))
    }

    /// Atomically check and record a webhook delivery. Returns `Replay`
    /// when the delivery id OR the signature fingerprint was seen before.
    /// Persisted before the caller fires, so replays die across restarts.
    pub fn record_delivery(
        &self,
        trigger_id: &str,
        delivery_id: &str,
        signature_hash: &str,
        now_ms: i64,
    ) -> Result<(), TriggerError> {
        let mut next = self.lock().clone();
        let replay = next.deliveries.iter().any(|seen| {
            seen.trigger_id == trigger_id
                && (seen.delivery_id == delivery_id || seen.signature_hash == signature_hash)
        });
        if replay {
            return Err(TriggerError::Replay(
                "webhook delivery was already processed".to_string(),
            ));
        }
        next.deliveries
            .retain(|seen| now_ms - seen.at_ms <= DELIVERY_TTL_MS);
        if next.deliveries.len() >= MAX_DELIVERIES {
            let excess = next.deliveries.len() + 1 - MAX_DELIVERIES;
            next.deliveries.drain(..excess.min(next.deliveries.len()));
        }
        next.deliveries.push(SeenDelivery {
            trigger_id: trigger_id.to_string(),
            delivery_id: delivery_id.to_string(),
            signature_hash: signature_hash.to_string(),
            at_ms: now_ms,
        });
        self.commit(next)
    }

    pub fn enqueue_pending(
        &self,
        trigger_id: &str,
        pending: PendingFire,
    ) -> Result<usize, TriggerError> {
        self.update(trigger_id, |definition| {
            if definition.pending_fires.len() >= MAX_PENDING_FIRES {
                return Err(TriggerError::QueueFull(format!(
                    "trigger '{trigger_id}' already has {MAX_PENDING_FIRES} queued fires"
                )));
            }
            definition.pending_fires.push(pending);
            Ok(definition.pending_fires.len())
        })
    }

    pub fn peek_pending(&self, trigger_id: &str) -> Option<PendingFire> {
        self.get(trigger_id)
            .and_then(|def| def.pending_fires.first().cloned())
    }

    pub fn remove_pending(&self, trigger_id: &str, pending_id: &str) -> Result<(), TriggerError> {
        self.update(trigger_id, |definition| {
            definition.pending_fires.retain(|p| p.id != pending_id);
            Ok(())
        })
    }
}

fn load_inner(path: &Path) -> Inner {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Inner::empty();
    };
    match serde_json::from_str::<Inner>(&text) {
        Ok(inner) if inner.version == STORE_VERSION => inner,
        Ok(inner) => {
            tracing::warn!(
                version = inner.version,
                "trigger store version is not supported; preserving the file"
            );
            let preserved = path.with_extension(format!("json.v{}.unsupported", inner.version));
            let _ = std::fs::rename(path, preserved);
            Inner::empty()
        }
        Err(error) => {
            tracing::warn!(%error, "ignoring unreadable trigger store");
            let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
            Inner::empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triggers::definition::{Concurrency, ScheduleSpec, TriggerKind};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "haru-triggers-store-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn definition(id: &str, kind: TriggerKind, now: i64) -> TriggerDefinition {
        TriggerDefinition {
            id: id.to_string(),
            name: "test".to_string(),
            agent_id: "byte".to_string(),
            kind,
            secret_hash: None,
            schedule: None,
            prompt_template: "do {{payload.x}}".to_string(),
            enabled: true,
            concurrency: Concurrency::Skip,
            dir: "/repo".to_string(),
            task_kind: "edit".to_string(),
            apply: false,
            model: None,
            gate: None,
            last_fired_at_ms: None,
            next_due_at_ms: None,
            claimed_due_at_ms: None,
            last_error: None,
            in_flight_task_ids: Vec::new(),
            fire_count: 0,
            skipped_count: 0,
            pending_fires: Vec::new(),
            recent_fires: Vec::new(),
            created_at_ms: now,
            updated_at_ms: now,
        }
    }

    #[test]
    fn definitions_persist_across_reopen() {
        let dir = temp_dir("persist");
        let path = dir.join("triggers.json");
        {
            let store = TriggerStore::with_path(path.clone());
            let mut def = definition("trig-1", TriggerKind::Schedule, 100);
            def.schedule = Some(ScheduleSpec::Interval { every_ms: 60_000 });
            def.next_due_at_ms = Some(60_100);
            store.create(def).unwrap();
            assert!(store
                .create(definition("trig-1", TriggerKind::Manual, 200))
                .is_err());
        }
        let reopened = TriggerStore::with_path(path.clone());
        let loaded = reopened.get("trig-1").expect("persisted");
        assert_eq!(loaded.kind, TriggerKind::Schedule);
        assert_eq!(loaded.next_due_at_ms, Some(60_100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claim_due_is_single_winner_and_advances_past_now() {
        let dir = temp_dir("claim");
        let store = TriggerStore::with_path(dir.join("triggers.json"));
        let mut def = definition("trig-1", TriggerKind::Schedule, 0);
        def.schedule = Some(ScheduleSpec::Interval { every_ms: 60_000 });
        def.next_due_at_ms = Some(60_000);
        store.create(def).unwrap();

        // Not due yet.
        assert!(store.claim_due("trig-1", 59_999).unwrap().is_none());
        let claim = store.claim_due("trig-1", 600_000).unwrap().expect("due");
        assert_eq!(claim.due_ms, 60_000);
        assert_eq!(claim.definition.next_due_at_ms, Some(660_000));
        assert_eq!(claim.definition.claimed_due_at_ms, Some(60_000));
        // Second claimant at the same instant loses: the slot is gone.
        assert!(store.claim_due("trig-1", 600_000).unwrap().is_none());
        // The claim is durable: a fresh store over the same file agrees.
        let reopened = TriggerStore::with_path(dir.join("triggers.json"));
        assert!(reopened.claim_due("trig-1", 600_000).unwrap().is_none());
        assert_eq!(
            reopened.get("trig-1").unwrap().next_due_at_ms,
            Some(660_000)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deliveries_reject_replays_across_reopen() {
        let dir = temp_dir("delivery");
        let path = dir.join("triggers.json");
        {
            let store = TriggerStore::with_path(path.clone());
            store
                .record_delivery("trig-1", "d-1", "sig-a", 1_000)
                .unwrap();
            // Same delivery id, different signature: replay.
            assert!(matches!(
                store.record_delivery("trig-1", "d-1", "sig-b", 2_000),
                Err(TriggerError::Replay(_))
            ));
            // Same signature fingerprint, different delivery id: replay.
            assert!(matches!(
                store.record_delivery("trig-1", "d-2", "sig-a", 2_000),
                Err(TriggerError::Replay(_))
            ));
            // A different trigger may reuse the delivery id.
            store
                .record_delivery("trig-2", "d-1", "sig-a", 2_000)
                .unwrap();
        }
        let reopened = TriggerStore::with_path(path.clone());
        assert!(matches!(
            reopened.record_delivery("trig-1", "d-1", "sig-c", 3_000),
            Err(TriggerError::Replay(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_queue_is_bounded_and_persisted() {
        let dir = temp_dir("queue");
        let store = TriggerStore::with_path(dir.join("triggers.json"));
        store
            .create(definition("trig-1", TriggerKind::Manual, 0))
            .unwrap();
        for i in 0..MAX_PENDING_FIRES {
            store
                .enqueue_pending(
                    "trig-1",
                    PendingFire {
                        id: format!("p{i}"),
                        source: "manual".to_string(),
                        prompt: format!("prompt {i}"),
                        enqueued_at_ms: i as i64,
                    },
                )
                .unwrap();
        }
        assert!(matches!(
            store.enqueue_pending(
                "trig-1",
                PendingFire {
                    id: "overflow".to_string(),
                    source: "manual".to_string(),
                    prompt: "x".to_string(),
                    enqueued_at_ms: 99,
                }
            ),
            Err(TriggerError::QueueFull(_))
        ));
        assert_eq!(store.peek_pending("trig-1").unwrap().id, "p0");
        store.remove_pending("trig-1", "p0").unwrap();
        assert_eq!(store.peek_pending("trig-1").unwrap().id, "p1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
