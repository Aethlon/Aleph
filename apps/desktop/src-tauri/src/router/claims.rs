//! Resource claims — the concurrency primitive the agent tool path never had.
//!
//! # The bug this exists for
//!
//! `swarm/commands.rs::DagTaskSpec::target_files` is declared, persisted and
//! threaded through the DAG runner — and never enforced. Two nodes whose
//! `target_files` overlap run concurrently inside `chunks(5)` and both write
//! the same file; the second write wins and the first agent's work is silently
//! gone. The same is true of two `delegate` sub-agents that both patch the same
//! module, and of a sub-agent racing the main agent.
//!
//! A claim is the missing lock: an agent takes a claim on the paths it is
//! about to write, and a conflicting claim is a denial with a reason the
//! caller can act on (retry later / claim a narrower path).
//!
//! # Semantics
//!
//! * **Path-prefix aware.** A claim on `src/auth` conflicts with
//!   `src/auth/token.rs`, and a claim on `src/auth/token.rs` conflicts with
//!   `src/auth`. Comparison is on normalised paths (`policy::normalize_path_key`),
//!   so `src/auth`, `src/auth/`, `src\auth` and `./src/auth` are one resource.
//! * **Exclusive by default.** `ClaimMode::Shared` is the read case: many
//!   readers, one writer. A writer is blocked by *any* claim, including
//!   another reader's.
//! * **Re-entrant for the owner.** An agent that already holds a claim may
//!   acquire an overlapping one; `may_proceed` has to be callable repeatedly by
//!   the same agent without deadlocking it against itself.
//! * **TTL.** Claims expire. A crashed agent must not pin a path forever, so
//!   every claim takes a deadline and `expire()` is called on every mutation.
//! * **Fail visible, fail loud.** Conflicts are returned, never silently
//!   downgraded to "proceed anyway".
//!
//! This module is persistence-free on purpose: [`InMemoryClaimStore`] is the
//! implementation, and the [`ClaimStore`] trait plus the `notify` hook are the
//! seam for a durable store (the natural one is a `resource_claims` table keyed
//! by project, exactly like the `vanta_world` claims but independent of it).

use parking_lot::{Mutex, RwLock};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

/// Default claim lifetime. Long enough for a large write, short enough that a
/// killed agent does not block a path for the rest of the session.
pub const DEFAULT_CLAIM_TTL_MS: u64 = 300_000;

/// Whether a claim excludes other claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClaimMode {
    /// Exclusive: nobody else may touch an overlapping resource.
    Exclusive,
    /// Shared: other shared claims are fine, any exclusive claim conflicts.
    Shared,
}

impl ClaimMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            ClaimMode::Exclusive => "exclusive",
            ClaimMode::Shared => "shared",
        }
    }

    pub fn parse_str(value: &str) -> Option<ClaimMode> {
        match value.trim().to_ascii_lowercase().as_str() {
            "exclusive" => Some(ClaimMode::Exclusive),
            "shared" => Some(ClaimMode::Shared),
            _ => None,
        }
    }
}

/// One agent's hold on one resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub agent_id: String,
    /// Normalised resource path (see [`ClaimStore`]).
    pub resource: String,
    pub mode: ClaimMode,
    pub acquired_ms: u64,
    /// `None` means "no deadline" — used only for explicitly long-lived claims
    /// (a whole-DAG reservation).
    pub expires_ms: Option<u64>,
}

impl Claim {
    pub fn new(
        agent_id: impl Into<String>,
        resource: impl Into<String>,
        mode: ClaimMode,
        now_ms: u64,
    ) -> Self {
        Claim {
            agent_id: agent_id.into(),
            resource: resource.into(),
            mode,
            acquired_ms: now_ms,
            expires_ms: Some(now_ms + DEFAULT_CLAIM_TTL_MS),
        }
    }

    pub fn with_ttl(mut self, ttl_ms: u64) -> Self {
        self.expires_ms = Some(self.acquired_ms + ttl_ms);
        self
    }

    pub fn without_ttl(mut self) -> Self {
        self.expires_ms = None;
        self
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        matches!(self.expires_ms, Some(deadline) if now_ms >= deadline)
    }
}

/// Two or more agents are fighting over one resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimConflict {
    /// The resource the caller asked for, normalised.
    pub resource: String,
    /// Everyone holding an overlapping claim, sorted and deduplicated.
    pub agents: Vec<String>,
}

impl ClaimConflict {
    /// The resource that is being fought over. `agents` holds *agent ids*, not
    /// resource names.
    pub fn resource(&self) -> &str {
        &self.resource
    }
}

impl fmt::Display for ClaimConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "resource '{}' is claimed by {}",
            self.resource,
            self.agents.join(", ")
        )
    }
}

impl std::error::Error for ClaimConflict {}

/// Why a claim could not be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    /// Someone else holds an overlapping claim.
    Conflict(ClaimConflict),
    /// The caller named no resource.
    EmptyResource,
    /// The store has no room. Fail closed: a full claim table must not read as
    /// "no claims held".
    TableFull { limit: usize },
}

impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClaimError::Conflict(c) => write!(f, "{}", c),
            ClaimError::EmptyResource => write!(f, "claim resource is empty"),
            ClaimError::TableFull { limit } => {
                write!(
                    f,
                    "claim table is full ({} claims); refusing to guess",
                    limit
                )
            }
        }
    }
}

impl std::error::Error for ClaimError {}

/// What happened, for the `notify` hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimEvent {
    Acquired(Claim),
    Released {
        agent_id: String,
        resource: String,
        /// `true` when the claim had already timed out and was swept.
        expired: bool,
    },
    Expired(Claim),
}

/// Called after every mutation, outside the lock, so a persistence callback can
/// re-enter the store (e.g. to write a row) without deadlocking.
pub type ClaimNotify = Arc<dyn Fn(&ClaimEvent) + Send + Sync>;

/// The claim store interface. Implemented in-memory here; a durable
/// implementation slots in behind the same trait.
pub trait ClaimStore: Send + Sync {
    /// Take a claim, or report who holds it. Idempotent for the same
    /// (agent, resource, mode).
    fn acquire(&self, claim: Claim, now_ms: u64) -> Result<Claim, ClaimError>;

    /// Drop the named claim. `Ok(false)` when there was nothing to drop —
    /// releasing a claim you do not hold is not an error, it is a no-op.
    fn release(&self, agent_id: &str, resource: &str) -> Result<bool, ClaimError>;

    /// Drop every claim held by one agent. Used when a run ends or aborts.
    fn release_all(&self, agent_id: &str) -> usize;

    /// Would this call be allowed? Non-mutating.
    fn may_proceed(
        &self,
        agent_id: &str,
        resource: &str,
        mode: ClaimMode,
        now_ms: u64,
    ) -> Result<(), ClaimConflict>;

    /// Every currently held claim, sorted by (agent, resource).
    fn claims(&self, now_ms: u64) -> Vec<Claim>;

    /// Claims held by one agent.
    fn held_by(&self, agent_id: &str, now_ms: u64) -> Vec<Claim>;

    /// Every resource that is contested right now — a claim is being held and
    /// at least one other agent has been refused on an overlapping path.
    /// `agents` lists everyone involved. This is a diagnostic view ("what is
    /// this run fighting over"), not a second locking mechanism: because
    /// `acquire` refuses overlaps, the contention is recorded at the refusal
    /// rather than inferred from the state.
    fn conflicts(&self, now_ms: u64) -> Vec<ClaimConflict>;

    /// Drop expired claims. Returns how many were dropped.
    fn expire(&self, now_ms: u64) -> usize;

    fn count(&self, now_ms: u64) -> usize;
}

/// In-memory, TTL-expiring, path-prefix-aware claim table.
pub struct InMemoryClaimStore {
    inner: RwLock<BTreeMap<String, Vec<Claim>>>,
    /// Resource currently being fought over ? every agent involved (the holder
    /// and whoever was refused). Populated by refused acquisitions; pruned when
    /// the last claim on the resource goes away. Without it `conflicts()` would
    /// always be empty, because a correct lock never *has* two agents on one
    /// path — the contention shows up as a refusal, not as state.
    contested: Mutex<BTreeMap<String, BTreeSet<String>>>,
    notify: Mutex<Option<ClaimNotify>>,
    max_claims: usize,
}

impl fmt::Debug for InMemoryClaimStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.read();
        f.debug_struct("InMemoryClaimStore")
            .field("claims", &inner.values().map(|c| c.len()).sum::<usize>())
            .field("contested", &self.contested.lock().len())
            .field("max_claims", &self.max_claims)
            .finish()
    }
}

impl Default for InMemoryClaimStore {
    fn default() -> Self {
        InMemoryClaimStore::new()
    }
}

impl InMemoryClaimStore {
    pub fn new() -> Self {
        InMemoryClaimStore {
            inner: RwLock::new(BTreeMap::new()),
            contested: Mutex::new(BTreeMap::new()),
            notify: Mutex::new(None),
            max_claims: 1_024,
        }
    }

    pub fn with_capacity(max_claims: usize) -> Self {
        InMemoryClaimStore {
            max_claims,
            ..InMemoryClaimStore::new()
        }
    }

    /// Install the persistence hook. Called outside the store lock.
    pub fn set_notify(&self, notify: ClaimNotify) {
        *self.notify.lock() = Some(notify);
    }

    /// Convenience: a shared handle to a fresh store. Test and standalone
    /// routers use this; the app's tool router uses [`Self::process_shared`].
    pub fn shared() -> Arc<InMemoryClaimStore> {
        Arc::new(InMemoryClaimStore::new())
    }

    /// The process-wide claim store behind the tool router.
    ///
    /// The router is rebuilt whenever the MCP tool set changes. A held claim
    /// belongs to a running agent, not to one router instance, so the rebuilt
    /// router must see the same table: a fresh store per rebuild silently
    /// dropped every reservation and let two agents write one file. The
    /// singleton lives here rather than in the bridge so every caller that
    /// asks for "the router's claims" gets the same table.
    pub fn process_shared() -> Arc<InMemoryClaimStore> {
        static SHARED: OnceLock<Arc<InMemoryClaimStore>> = OnceLock::new();
        SHARED
            .get_or_init(|| Arc::new(InMemoryClaimStore::new()))
            .clone()
    }

    fn emit(&self, event: ClaimEvent) {
        let hook = { self.notify.lock().clone() };
        if let Some(hook) = hook {
            hook(&event);
        }
    }

    /// Which of `held` (overlapping claims) actually block `incoming`.
    ///
    /// Shared + Shared is fine. Everything else with a *different* agent in it
    /// is a conflict.
    fn blocking_agents(held: &[Claim], agent_id: &str, mode: ClaimMode) -> Vec<String> {
        let mut agents: Vec<String> = held
            .iter()
            .filter(|c| c.agent_id != agent_id)
            // Two readers coexist; every other pairing is a conflict.
            .filter(|c| !matches!((c.mode, mode), (ClaimMode::Shared, ClaimMode::Shared)))
            .map(|c| c.agent_id.clone())
            .collect();
        agents.sort();
        agents.dedup();
        agents
    }

    /// Record that `refused` was turned away from `held`'s resource. Called
    /// with the store lock held.
    fn mark_contested(&self, held: &[Claim], refused: &str) {
        let mut contested = self.contested.lock();
        for claim in held {
            if claim.agent_id == refused {
                continue;
            }
            let entry = contested.entry(claim.resource.clone()).or_default();
            entry.insert(claim.agent_id.clone());
            entry.insert(refused.to_string());
        }
    }

    /// Drop contested entries whose resource nobody holds any more.
    ///
    /// The caller must already hold the store's write lock, so `held` is passed in
    /// rather than re-read: `parking_lot::RwLock` is not reentrant, and taking
    /// `inner` again here would deadlock every mutation path.
    fn prune_contested(&self, held: impl Iterator<Item = String>) {
        let keys: Vec<String> = held.collect();
        let mut contested = self.contested.lock();
        contested.retain(|resource, _| keys.iter().any(|key| resources_overlap(key, resource)));
    }
}

impl ClaimStore for InMemoryClaimStore {
    fn acquire(&self, mut claim: Claim, now_ms: u64) -> Result<Claim, ClaimError> {
        claim.resource = normalize_resource(&claim.resource);
        if claim.resource.is_empty() {
            return Err(ClaimError::EmptyResource);
        }
        // Sweep first: an expired claim must never block, and this is the only
        // place claims are created.
        let swept = self.expire(now_ms);
        let _ = swept;

        let mut inner = self.inner.write();
        let held: Vec<Claim> = inner
            .values()
            .flat_map(|v| v.iter())
            // Only claims that actually *overlap* this resource can block it.
            // Without this filter every claim in the table collides with every
            // other one, which would serialise the whole run on one path.
            .filter(|c| resources_overlap(&c.resource, &claim.resource))
            .filter(|c| c.expires_ms.map(|d| now_ms < d).unwrap_or(true))
            .cloned()
            .collect();

        let blocking = Self::blocking_agents(&held, &claim.agent_id, claim.mode);
        if !blocking.is_empty() {
            self.mark_contested(&held, &claim.agent_id);
            drop(inner);
            return Err(ClaimError::Conflict(ClaimConflict {
                resource: claim.resource.clone(),
                agents: blocking,
            }));
        }

        let already_held = inner
            .get(&claim.resource)
            .map(|bucket| {
                bucket
                    .iter()
                    .any(|c| c.agent_id == claim.agent_id && c.mode == claim.mode)
            })
            .unwrap_or(false);
        if !already_held {
            let total: usize = inner.values().map(|v| v.len()).sum();
            if total >= self.max_claims {
                // Roll back nothing: nothing was written yet.
                drop(inner);
                return Err(ClaimError::TableFull {
                    limit: self.max_claims,
                });
            }
            inner
                .entry(claim.resource.clone())
                .or_default()
                .push(claim.clone());
        }
        self.prune_contested(inner.keys().cloned());
        drop(inner);
        self.emit(ClaimEvent::Acquired(claim.clone()));
        Ok(claim)
    }

    fn release(&self, agent_id: &str, resource: &str) -> Result<bool, ClaimError> {
        let resource = normalize_resource(resource);
        if resource.is_empty() {
            return Err(ClaimError::EmptyResource);
        }
        // `release` ignores the clock: it drops the row whether or not the TTL
        // has passed. That is why the emitted event is always `expired: false`
        // — `expired: true` is reserved for the TTL sweep in `expire`, so a
        // persistence callback can tell a voluntary release from a timeout.
        let removed = {
            let mut inner = self.inner.write();
            let mut removed = None;
            if let Some(bucket) = inner.get_mut(&resource) {
                if let Some(pos) = bucket.iter().position(|c| c.agent_id == agent_id) {
                    removed = Some(bucket.remove(pos));
                }
                if bucket.is_empty() {
                    inner.remove(&resource);
                }
            }
            self.prune_contested(inner.keys().cloned());
            removed
        };
        match removed {
            Some(_) => {
                self.emit(ClaimEvent::Released {
                    agent_id: agent_id.to_string(),
                    resource,
                    expired: false,
                });
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn release_all(&self, agent_id: &str) -> usize {
        let mut inner = self.inner.write();
        let mut released = Vec::new();
        inner.retain(|_, bucket| {
            bucket.retain(|c| {
                let keep = c.agent_id != agent_id;
                if !keep {
                    released.push(c.clone());
                }
                keep
            });
            !bucket.is_empty()
        });
        self.prune_contested(inner.keys().cloned());
        drop(inner);
        let count = released.len();
        for claim in released {
            self.emit(ClaimEvent::Released {
                agent_id: claim.agent_id,
                resource: claim.resource,
                expired: false,
            });
        }
        count
    }

    fn may_proceed(
        &self,
        agent_id: &str,
        resource: &str,
        mode: ClaimMode,
        now_ms: u64,
    ) -> Result<(), ClaimConflict> {
        let resource = normalize_resource(resource);
        if resource.is_empty() {
            return Err(ClaimConflict {
                resource,
                agents: Vec::new(),
            });
        }
        let inner = self.inner.read();
        let held: Vec<Claim> = inner
            .values()
            .flat_map(|v| v.iter())
            .filter(|c| !c.is_expired(now_ms))
            .filter(|c| resources_overlap(&c.resource, &resource))
            .cloned()
            .collect();
        drop(inner);
        let blocking = Self::blocking_agents(&held, agent_id, mode);
        if blocking.is_empty() {
            Ok(())
        } else {
            Err(ClaimConflict {
                resource,
                agents: blocking,
            })
        }
    }

    fn claims(&self, now_ms: u64) -> Vec<Claim> {
        let inner = self.inner.read();
        let mut out: Vec<Claim> = inner
            .values()
            .flat_map(|v| v.iter())
            .filter(|c| !c.is_expired(now_ms))
            .cloned()
            .collect();
        out.sort_by(|a, b| (&a.agent_id, &a.resource).cmp(&(&b.agent_id, &b.resource)));
        out
    }

    fn held_by(&self, agent_id: &str, now_ms: u64) -> Vec<Claim> {
        self.claims(now_ms)
            .into_iter()
            .filter(|c| c.agent_id == agent_id)
            .collect()
    }

    fn conflicts(&self, now_ms: u64) -> Vec<ClaimConflict> {
        // Only live claims count, and only while the contention is still live:
        // an entry is pruned when the last claim on the resource goes away.
        let held = self.claims(now_ms);
        self.expire(now_ms);
        let contested = self.contested.lock();
        let mut out: Vec<ClaimConflict> = contested
            .iter()
            .filter(|(resource, _)| {
                held.iter()
                    .any(|c| resources_overlap(&c.resource, resource))
            })
            .map(|(resource, agents)| ClaimConflict {
                resource: resource.clone(),
                agents: agents.iter().cloned().collect(),
            })
            .collect();
        out.sort_by(|a, b| a.resource.cmp(&b.resource));
        out
    }

    fn expire(&self, now_ms: u64) -> usize {
        let mut inner = self.inner.write();
        let mut gone = Vec::new();
        inner.retain(|_, bucket| {
            bucket.retain(|c| {
                let keep = !c.is_expired(now_ms);
                if !keep {
                    gone.push(c.clone());
                }
                keep
            });
            !bucket.is_empty()
        });
        self.prune_contested(inner.keys().cloned());
        drop(inner);
        let count = gone.len();
        for claim in gone {
            self.emit(ClaimEvent::Released {
                agent_id: claim.agent_id.clone(),
                resource: claim.resource.clone(),
                expired: true,
            });
            self.emit(ClaimEvent::Expired(claim));
        }
        count
    }

    fn count(&self, now_ms: u64) -> usize {
        self.claims(now_ms).len()
    }
}

/// Canonical claim key: trimmed, lowercased, forward slashes, `.` dropped,
/// `..` resolved, no trailing slash. A blank resource normalises to the empty
/// string, which every entry point refuses.
///
/// A relative resource is left relative — the router resolves paths against
/// the sandbox root *before* claiming, so by the time a claim exists it is
/// absolute. Relative keys still normalise consistently, which is what matters
/// for tests and for callers that key on repo-relative paths.
pub fn normalize_resource(resource: &str) -> String {
    let mut acc: Vec<String> = Vec::new();
    for part in resource.trim().replace('\\', "/").split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                acc.pop();
            }
            other => acc.push(other.to_ascii_lowercase()),
        }
    }
    acc.join("/")
}

/// Whether two normalised resources overlap: equal, or one is a path prefix of
/// the other *at a segment boundary* (`src/auth` covers `src/auth/token.rs`,
/// but not `src/author.rs`).
pub fn resources_overlap(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    a.starts_with(&format!("{}/", b)) || b.starts_with(&format!("{}/", a))
}

/// Scoped helper: a claim that releases itself when dropped.
///
/// The dispatcher holds one of these across `execute`, so a timeout, a
/// cancellation or a panic all release the path — a lock that leaks on the
/// error path is worse than no lock.
pub struct ClaimGuard {
    store: Arc<dyn ClaimStore>,
    agent_id: String,
    resources: Vec<String>,
    armed: Mutex<bool>,
}

impl fmt::Debug for ClaimGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimGuard")
            .field("agent_id", &self.agent_id)
            .field("resources", &self.resources)
            .field("armed", &*self.armed.lock())
            .finish()
    }
}

impl ClaimGuard {
    pub fn new(store: Arc<dyn ClaimStore>, agent_id: &str, resources: Vec<String>) -> Self {
        ClaimGuard {
            store,
            agent_id: agent_id.to_string(),
            resources,
            armed: Mutex::new(true),
        }
    }

    pub fn resources(&self) -> &[String] {
        &self.resources
    }

    /// Release now and disarm, so the `Drop` does not repeat it.
    pub fn release(&self) -> usize {
        let mut armed = self.armed.lock();
        if !*armed {
            return 0;
        }
        *armed = false;
        drop(armed);
        let mut released = 0;
        for resource in &self.resources {
            if self
                .store
                .release(&self.agent_id, resource)
                .unwrap_or(false)
            {
                released += 1;
            }
        }
        released
    }
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn claim(agent: &str, resource: &str) -> Claim {
        Claim::new(agent, resource, ClaimMode::Exclusive, 0)
    }

    fn shared(agent: &str, resource: &str) -> Claim {
        Claim::new(agent, resource, ClaimMode::Shared, 0)
    }

    #[test]
    fn acquire_and_release_round_trip() {
        let store = InMemoryClaimStore::new();
        let c = store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
        assert_eq!(c.resource, "src/a.rs");
        assert_eq!(c.mode, ClaimMode::Exclusive);
        assert_eq!(store.count(0), 1);

        assert_eq!(store.held_by("a1", 0).len(), 1);
        assert!(store.release("a1", "src/a.rs").unwrap());
        assert_eq!(store.count(0), 0);
        // Releasing again is a no-op, not an error.
        assert!(!store.release("a1", "src/a.rs").unwrap());
        // Releasing for someone else never works.
        assert!(!store.release("a2", "src/a.rs").unwrap());
    }

    #[test]
    fn acquire_is_idempotent_for_the_same_agent_and_mode() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
        store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
        assert_eq!(store.count(0), 1);
    }

    #[test]
    fn empty_resource_is_refused() {
        let store = InMemoryClaimStore::new();
        assert_eq!(
            store.acquire(claim("a1", "  "), 0),
            Err(ClaimError::EmptyResource)
        );
        assert_eq!(store.release("a1", ""), Err(ClaimError::EmptyResource));
    }

    #[test]
    fn exclusive_claims_conflict() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
        let err = store.acquire(claim("a2", "src/a.rs"), 0).unwrap_err();
        match err {
            ClaimError::Conflict(c) => {
                assert_eq!(c.resource, "src/a.rs");
                assert_eq!(c.agents, vec!["a1"]);
                assert!(c.to_string().contains("a1"));
            }
            other => panic!("expected a conflict, got {:?}", other),
        }
        assert_eq!(store.count(0), 1);
    }

    #[test]
    fn prefix_conflicts_in_both_directions() {
        let store = InMemoryClaimStore::new();
        // A directory claim blocks a file inside it.
        store.acquire(claim("a1", "src/auth"), 0).unwrap();
        let err = store
            .acquire(claim("a2", "src/auth/token.rs"), 0)
            .unwrap_err();
        assert!(matches!(err, ClaimError::Conflict(_)), "{:?}", err);

        // And a file claim blocks a claim on the directory.
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/auth/token.rs"), 0).unwrap();
        let err = store.acquire(claim("a2", "src/auth"), 0).unwrap_err();
        assert!(matches!(err, ClaimError::Conflict(_)), "{:?}", err);
    }

    #[test]
    fn sibling_prefixes_do_not_conflict() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/auth"), 0).unwrap();
        // `src/author.rs` shares a string prefix but not a path boundary.
        assert!(store.acquire(claim("a2", "src/author.rs"), 0).is_ok());
        assert!(store.acquire(claim("a3", "src/author"), 0).is_ok());
        assert_eq!(store.count(0), 3);
        assert!(store.conflicts(0).is_empty());
    }

    #[test]
    fn path_spellings_normalise_to_one_resource() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "/repo/src/auth/"), 0).unwrap();
        for spelling in [
            "/repo/src/auth",
            "/repo/./src/auth",
            "\\repo\\src\\auth",
            "/REPO/src/auth/token.rs",
            "/repo/src/auth/../auth",
        ] {
            assert!(
                matches!(
                    store.acquire(claim("a2", spelling), 0),
                    Err(ClaimError::Conflict { .. })
                ),
                "{} should collide",
                spelling
            );
        }
        assert_eq!(
            normalize_resource("/repo/./src/../src/auth/"),
            "repo/src/auth"
        );
        assert_eq!(normalize_resource("../up"), "up");
    }

    #[test]
    fn shared_claims_coexist_but_block_writers() {
        let store = InMemoryClaimStore::new();
        store.acquire(shared("r1", "src/a.rs"), 0).unwrap();
        store.acquire(shared("r2", "src/a.rs"), 0).unwrap();
        assert_eq!(store.count(0), 2);
        assert!(
            store.conflicts(0).is_empty(),
            "two readers are not a conflict"
        );

        // A writer is refused.
        assert!(matches!(
            store.acquire(claim("w1", "src/a.rs"), 0),
            Err(ClaimError::Conflict(_))
        ));
        assert!(matches!(
            store.may_proceed("w1", "src/a.rs", ClaimMode::Exclusive, 0),
            Err(ClaimConflict { .. })
        ));

        // A reader is refused while a writer holds it.
        let store = InMemoryClaimStore::new();
        store.acquire(claim("w1", "src/a.rs"), 0).unwrap();
        assert!(store.acquire(shared("r1", "src/a.rs"), 0).is_err());
        assert!(store
            .may_proceed("r1", "src/a.rs", ClaimMode::Shared, 0)
            .is_err());
        // Readers see each other fine.
        assert!(store
            .may_proceed("w1", "src/a.rs", ClaimMode::Shared, 0)
            .is_ok());
    }

    #[test]
    fn the_owner_may_reacquire_over_its_own_claim() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/auth"), 0).unwrap();
        // `may_proceed` must be callable repeatedly by the holder.
        assert!(store
            .may_proceed("a1", "src/auth/token.rs", ClaimMode::Exclusive, 0)
            .is_ok());
        assert!(store.acquire(claim("a1", "src/auth/token.rs"), 0).is_ok());
        assert_eq!(store.held_by("a1", 0).len(), 2);
    }

    #[test]
    fn may_proceed_does_not_mutate() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
        assert!(store
            .may_proceed("a2", "src/b.rs", ClaimMode::Exclusive, 0)
            .is_ok());
        assert!(store
            .may_proceed("a2", "src/a.rs", ClaimMode::Exclusive, 0)
            .is_err());
        assert_eq!(store.count(0), 1);
        assert_eq!(store.held_by("a2", 0).len(), 0);
    }

    #[test]
    fn ttl_expiry_frees_the_resource() {
        let store = InMemoryClaimStore::new();
        store
            .acquire(claim("a1", "src/a.rs").with_ttl(1_000), 0)
            .unwrap();
        // Before the deadline the claim still blocks.
        assert!(store.acquire(claim("a2", "src/a.rs"), 999).is_err());
        // At the deadline it does not.
        assert!(store.acquire(claim("a2", "src/a.rs"), 1_000).is_ok());
        assert_eq!(store.held_by("a1", 1_000).len(), 0);
    }

    #[test]
    fn explicit_expire_sweeps_and_reports() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "a").with_ttl(10), 0).unwrap();
        store.acquire(claim("a1", "b").with_ttl(100), 0).unwrap();
        store.acquire(claim("a2", "c").without_ttl(), 0).unwrap();
        assert_eq!(store.count(0), 3);
        assert_eq!(store.expire(50), 1);
        assert_eq!(store.count(0), 2);
        // The swept claim is gone from its owner's view; the other two are not.
        assert_eq!(store.held_by("a1", 50).len(), 1);
        assert!(store.held_by("a1", 50)[0].resource == "b");
        // A claim with no TTL never expires; the one with `ttl(100)` has by now.
        assert_eq!(store.expire(u64::MAX / 2), 1);
        assert_eq!(store.expire(u64::MAX / 2), 0);
        assert_eq!(store.held_by("a2", 0).len(), 1);
    }

    #[test]
    fn release_all_frees_every_resource_an_agent_held() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
        store.acquire(claim("a1", "src/b.rs"), 0).unwrap();
        store.acquire(claim("a2", "src/c.rs"), 0).unwrap();
        assert_eq!(store.release_all("a1"), 2);
        assert_eq!(store.release_all("a1"), 0);
        assert_eq!(store.count(0), 1);
        assert!(store.acquire(claim("a3", "src/a.rs"), 0).is_ok());
    }

    #[test]
    fn multi_agent_conflicts_are_reported_once_per_resource() {
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "src/auth"), 0).unwrap();
        // Refused, and the refusal is what makes the resource contested.
        assert!(matches!(
            store.acquire(claim("a2", "src/auth/token.rs"), 0),
            Err(ClaimError::Conflict(_))
        ));
        store.acquire(claim("a3", "docs/readme.md"), 0).unwrap();

        let conflicts = store.conflicts(0);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].resource, "src/auth");
        assert_eq!(conflicts[0].agents, vec!["a1", "a2"]);

        // Three agents on one subtree still yield one entry, naming all of
        // them: `a3` is not a special case just because it aimed deeper.
        let store = InMemoryClaimStore::new();
        store.acquire(claim("a1", "x"), 0).unwrap();
        assert!(store.acquire(claim("a2", "x/y"), 0).is_err());
        assert!(store.acquire(claim("a3", "x/y/z"), 0).is_err());
        let conflicts = store.conflicts(0);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].agents, vec!["a1", "a2", "a3"]);

        // Releasing the holder ends the contention.
        store.release("a1", "x").unwrap();
        assert!(store.conflicts(0).is_empty());
    }

    #[test]
    fn conflict_lists_every_holder() {
        let store = InMemoryClaimStore::new();
        store.acquire(shared("r1", "src/a.rs"), 0).unwrap();
        store.acquire(shared("r2", "src/a.rs"), 0).unwrap();
        store.acquire(claim("w1", "src/a.rs"), 0).unwrap_err();
        // The writer sees both readers.
        let err = store.acquire(claim("w1", "src/a.rs"), 0).unwrap_err();
        match err {
            ClaimError::Conflict(c) => assert_eq!(c.agents, vec!["r1", "r2"]),
            other => panic!("{:?}", other),
        }
    }

    #[test]
    fn capacity_limit_fails_closed() {
        let store = InMemoryClaimStore::with_capacity(2);
        store.acquire(claim("a1", "a"), 0).unwrap();
        store.acquire(claim("a1", "b"), 0).unwrap();
        assert_eq!(
            store.acquire(claim("a2", "c"), 0),
            Err(ClaimError::TableFull { limit: 2 })
        );
        // Idempotent re-acquire does not consume capacity.
        assert!(store.acquire(claim("a1", "a"), 0).is_ok());
        assert_eq!(store.count(0), 2);
    }

    #[test]
    fn notify_hook_sees_every_mutation() {
        let store = InMemoryClaimStore::new();
        let events: Arc<Mutex<Vec<ClaimEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        store.set_notify(Arc::new(move |event: &ClaimEvent| {
            sink.lock().push(event.clone());
        }));

        store.acquire(claim("a1", "a").with_ttl(10), 0).unwrap();
        store.release("a1", "a").unwrap();
        store.acquire(claim("a1", "b").with_ttl(10), 0).unwrap();
        store.expire(100);
        store.release_all("a1");

        let events = events.lock();
        assert!(matches!(events[0], ClaimEvent::Acquired(_)));
        assert!(matches!(
            events[1],
            ClaimEvent::Released { expired: false, .. }
        ));
        assert!(matches!(events[2], ClaimEvent::Acquired(_)));
        assert!(matches!(
            events[3],
            ClaimEvent::Released { expired: true, .. }
        ));
        assert!(matches!(events[4], ClaimEvent::Expired(_)));
        assert_eq!(events.len(), 5);
    }

    #[test]
    fn notify_hook_can_reenter_the_store() {
        let store = Arc::new(InMemoryClaimStore::new());
        let inner = store.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        store.set_notify(Arc::new(move |event: &ClaimEvent| {
            counter.fetch_add(1, Ordering::SeqCst);
            // Re-entering must not deadlock.
            if let ClaimEvent::Acquired(_) = event {
                let _ = inner.claims(0);
            }
        }));
        store.acquire(claim("a1", "a"), 0).unwrap();
        store.acquire(claim("a1", "b"), 0).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn claim_guard_releases_on_drop() {
        let store: Arc<dyn ClaimStore> = InMemoryClaimStore::shared();
        {
            let _guard = ClaimGuard::new(store.clone(), "a1", vec!["src/a.rs".to_string()]);
            store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
            assert!(store
                .may_proceed("a2", "src/a.rs", ClaimMode::Exclusive, 0)
                .is_err());
        }
        assert_eq!(store.count(0), 0);
        assert!(store
            .may_proceed("a2", "src/a.rs", ClaimMode::Exclusive, 0)
            .is_ok());
    }

    #[test]
    fn claim_guard_explicit_release_disarms_the_drop() {
        let events = Arc::new(AtomicUsize::new(0));
        let store = InMemoryClaimStore::new();
        let sink = events.clone();
        store.set_notify(Arc::new(move |_| {
            sink.fetch_add(1, Ordering::SeqCst);
        }));
        let store: Arc<dyn ClaimStore> = Arc::new(store);
        store.acquire(claim("a1", "src/a.rs"), 0).unwrap();
        assert_eq!(events.load(Ordering::SeqCst), 1, "the acquire is one event");
        {
            let guard = ClaimGuard::new(store.clone(), "a1", vec!["src/a.rs".to_string()]);
            assert_eq!(guard.release(), 1);
            assert_eq!(guard.release(), 0, "already disarmed");
            assert_eq!(events.load(Ordering::SeqCst), 2);
        }
        assert_eq!(
            events.load(Ordering::SeqCst),
            2,
            "drop must not repeat the release"
        );
    }

    #[test]
    fn claim_expiry_helpers() {
        let c = claim("a", "r").with_ttl(10);
        assert!(!c.is_expired(9));
        assert!(c.is_expired(10));
        assert!(c.is_expired(11));
        assert!(!claim("a", "r").without_ttl().is_expired(u64::MAX));
        let c = Claim::new("a", "r", ClaimMode::Shared, 5);
        assert_eq!(c.expires_ms, Some(5 + DEFAULT_CLAIM_TTL_MS));
    }

    #[test]
    fn mode_strings_round_trip() {
        assert_eq!(
            ClaimMode::parse_str("Exclusive"),
            Some(ClaimMode::Exclusive)
        );
        assert_eq!(ClaimMode::parse_str(" shared "), Some(ClaimMode::Shared));
        assert_eq!(ClaimMode::parse_str("other"), None);
        assert_eq!(ClaimMode::Exclusive.as_str(), "exclusive");
    }

    #[test]
    fn resources_overlap_helper() {
        assert!(resources_overlap("a", "a"));
        assert!(resources_overlap("a", "a/b"));
        assert!(resources_overlap("a/b", "a"));
        assert!(!resources_overlap("a", "ab"));
        assert!(!resources_overlap("", "a"));
        assert!(!resources_overlap("a", ""));
    }

    #[test]
    fn claims_are_safe_from_several_threads() {
        let store = InMemoryClaimStore::shared();
        let granted = Arc::new(Mutex::new(Vec::new()));
        let mut handles = Vec::new();
        for i in 0..6 {
            let store = store.clone();
            let granted = granted.clone();
            handles.push(std::thread::spawn(move || {
                for j in 0..20 {
                    let resource = format!("file_{}.txt", j);
                    if let Ok(claim) = store.acquire(claim(&format!("a{}", i), &resource), 0) {
                        granted.lock().push(claim);
                    }
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        // 120 acquisitions, 20 distinct files, 6 agents ? exactly 20 claims.
        assert_eq!(granted.lock().len(), 20);
        assert_eq!(store.count(0), 20);
    }

    #[test]
    fn process_shared_is_one_store_for_the_whole_process() {
        let pid = std::process::id();
        let agent = format!("singleton-agent-{pid}");
        let resource = format!("singleton/{pid}.rs");

        let first = InMemoryClaimStore::process_shared();
        first
            .acquire(claim(&agent, &resource), 0)
            .expect("claim on the process store");
        let second = InMemoryClaimStore::process_shared();
        assert!(
            Arc::ptr_eq(&first, &second),
            "every caller must get the same router claim table"
        );
        assert_eq!(second.held_by(&agent, 0).len(), 1);
        // `shared()` stays a fresh store for tests/standalone routers.
        assert!(!Arc::ptr_eq(&first, &InMemoryClaimStore::shared()));
        second.release_all(&agent);
    }
}
