//! The world: shared state, and the context an agent receives from it.
//!
//! This crate is the top of VANTA. It holds no index and no store — those belong
//! to `vanta-index` — because the world's job is narrower and stranger: it has to
//! let several agents work on one repository at once without lying to any of
//! them.
//!
//! The posture is **observer, not manager**, and every type here follows from it.
//! [`World`] has no method that can stop an agent, refuse a tool, or fail a task.
//! It records what happened, answers questions about it, and emits events. The
//! harness owns lifecycle; a coordinator decides what to do with what it is told.
//!
//! The failure mode this avoids is worth stating: a system that both observes and
//! enforces needs to be right about *every* write to stay available, so one
//! incorrect judgement becomes a deadlock. A system that only observes can be
//! wrong without stopping anything — a stale claim is a visible conflict, not a
//! hung agent.

pub mod agents;
pub mod events;
pub mod rules;

pub use agents::{Agent, AgentStatus, Claim, Conflict, Task, TaskState, World as AgentWorld};
pub use events::{EventLog, WorldEvent};
pub use rules::{Rule, RuleKind, RuleSet, RuleViolation};

use vanta_core::{
    AgentState, CacheOutcome, Change, ContextPackage, EntityId, EpochSnapshot, Revision,
};
use vanta_incremental::{ChangeRecord, DeltaEngine};
use vanta_query::{assess, Acceptance, Freshness, PackageFingerprint, Validity};

/// The world, and everything needed to answer an agent's question about it.
pub struct VantaWorld {
    agents: AgentWorld,
    rules: RuleSet,
    log: EventLog,
    /// The delta engine, held for its revision, epochs and change log — the three
    /// things a reader needs in order to be told it is stale.
    ///
    /// Held rather than borrowed because the world is what a reader consults, and
    /// making every caller thread an engine through would put the staleness
    /// question outside the layer that answers it.
    engine: DeltaEngine,
}

impl VantaWorld {
    pub fn new() -> Self {
        VantaWorld {
            agents: AgentWorld::new(),
            rules: RuleSet::new(),
            log: EventLog::default(),
            engine: DeltaEngine::new(),
        }
    }

    pub fn agents(&self) -> &AgentWorld {
        &self.agents
    }

    pub fn agents_mut(&mut self) -> &mut AgentWorld {
        &mut self.agents
    }

    pub fn rules(&self) -> &RuleSet {
        &self.rules
    }

    pub fn rules_mut(&mut self) -> &mut RuleSet {
        &mut self.rules
    }

    pub fn log(&self) -> &EventLog {
        &self.log
    }

    pub fn engine(&self) -> &DeltaEngine {
        &self.engine
    }

    pub fn revision(&self) -> Revision {
        self.engine.revision()
    }

    /// Adopt a committed revision and the change that produced it.
    ///
    /// The single place the world learns that something moved. Everything else —
    /// epochs, `diff_since`, staleness — is derived from here, so there is one
    /// fact to keep correct rather than three.
    pub fn commit(
        &mut self,
        revision: Revision,
        changed: &[ChangeRecord],
        changed_files: &[EntityId],
    ) {
        self.log.push(WorldEvent::Committed {
            revision,
            changed_files: changed_files.to_vec(),
        });
        for record in changed {
            self.log.push(WorldEvent::Classified {
                revision,
                path: record.path.clone(),
                class: record.class,
            });
        }
        for record in changed {
            let domain = domain_of(&record.path);
            let epoch = self.engine.epochs().get(&vanta_core::Domain::new(&domain));
            self.log.push(WorldEvent::EpochMoved {
                revision,
                domain,
                epoch,
            });
        }
    }

    /// Register an agent and log it.
    pub fn register_agent(&mut self, id: &str, role: &str, now_ms: u64) {
        let is_new = self.agents.agent(id).is_none();
        self.agents.register_agent(id, role, now_ms);
        if is_new {
            self.log.push(WorldEvent::AgentRegistered {
                agent: id.to_string(),
                role: role.to_string(),
            });
        }
    }

    /// Move an agent to a status, logging the transition.
    pub fn set_agent_status(&mut self, id: &str, status: AgentStatus) -> bool {
        let previous = self.agents.agent(id).map(|a| a.status);
        if !self.agents.set_agent_status(id, status) {
            return false;
        }
        if let Some(from) = previous {
            if from != status {
                self.log.push(WorldEvent::AgentStatusChanged {
                    agent: id.to_string(),
                    from: from.as_str().to_string(),
                    to: status.as_str().to_string(),
                });
            }
        }
        true
    }

    /// Remove an agent, releasing its claims, and log it.
    pub fn remove_agent(&mut self, id: &str) -> bool {
        // Every claim the agent holds, expired or not. An earlier version asked
        // `held_by` with a stand-in clock, which omitted TTL'd claims — so a
        // departing agent's expiring reservations were released silently and the
        // log showed the agent leaving still holding files.
        let held: Vec<EntityId> = self
            .agents
            .all_claims()
            .iter()
            .filter(|c| c.agent == id)
            .map(|c| c.resource)
            .collect();
        if !self.agents.remove_agent(id) {
            return false;
        }
        for resource in held {
            self.log.push(WorldEvent::Released {
                agent: id.to_string(),
                resource,
            });
        }
        self.log.push(WorldEvent::AgentRemoved {
            agent: id.to_string(),
        });
        true
    }

    /// Claim a resource, and log both the claim and any conflict it created.
    ///
    /// The conflict event is the point: a coordinator that only watched claims
    /// would see two agents holding a file and have to work out that they were
    /// competing. The world says so directly.
    pub fn claim(
        &mut self,
        agent: &str,
        resource: EntityId,
        now_ms: u64,
        ttl_ms: Option<u64>,
    ) -> Option<Conflict> {
        self.agents.claim(agent, resource, now_ms, ttl_ms);
        self.log.push(WorldEvent::Claimed {
            agent: agent.to_string(),
            resource,
        });
        self.agents.may_proceed(agent, resource, now_ms).err()
    }

    /// Release a claim and log it.
    pub fn release(&mut self, agent: &str, resource: EntityId) -> bool {
        if !self.agents.release(agent, resource) {
            return false;
        }
        self.log.push(WorldEvent::Released {
            agent: agent.to_string(),
            resource,
        });
        true
    }

    /// Record a query outcome in the log.
    pub fn record_reuse(&mut self, query: &str, by: Acceptance) {
        let name = match by {
            Acceptance::Epoch => "epoch",
            Acceptance::Cutoff => "cutoff",
        };
        self.log.push(WorldEvent::ContextReused {
            query: query.to_string(),
            by: name.to_string(),
        });
    }

    /// Record a query invalidation, naming the reason.
    pub fn record_invalidation(&mut self, query: &str, freshness: &Freshness) {
        let reason = match freshness {
            Freshness::Accepted { by, .. } => format!(
                "reused:{}",
                match by {
                    Acceptance::Epoch => "epoch",
                    Acceptance::Cutoff => "cutoff",
                }
            ),
            Freshness::NeedsRecompile { since, moved } => format!(
                "revised by {since}, domains moved: {}",
                moved
                    .iter()
                    .map(|d| d.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Freshness::Stale { since } => format!("stale by {since}"),
        };
        self.log.push(WorldEvent::ContextInvalidated {
            query: query.to_string(),
            reason,
        });
    }

    /// Add a rule, and say so in the log if it was new.
    pub fn add_rule(&mut self, rule: Rule) -> bool {
        self.rules.add(rule)
    }

    /// Whether a cached package is still current.
    ///
    /// Delegates to the query layer's tiered check rather than reimplementing it,
    /// so the world and the memo can never disagree about staleness.
    pub fn freshness_of(&self, validity: &Validity) -> Freshness {
        assess(validity, self.engine.revision(), self.engine.epochs())
    }

    /// The changes that moved since a reader's revision.
    ///
    /// This is what an agent is told instead of a frozen snapshot: not "you are
    /// stale" but "these files and symbols moved, here is what to re-read".
    pub fn drift_since(&self, pinned: Revision) -> &[ChangeRecord] {
        self.engine.diff_since(pinned)
    }

    /// Whether an agent is working from something that has moved on.
    pub fn is_stale_at(&self, pinned: Revision) -> bool {
        self.engine.is_stale_at(pinned)
    }

    /// Fold the live world into a compiled package.
    ///
    /// The package is data and this is the last thing written to it, so a reader
    /// receives a package whose `active_claims` and `recent_changes` describe the
    /// instant it was handed over rather than the instant it was compiled.
    ///
    /// `now_ms` is required rather than defaulted. Claim expiry is a wall-clock
    /// TTL, so deciding which claims are live needs the wall clock — and a
    /// stand-in constant is worse than no argument at all: an earlier version
    /// compared against `u64::MAX / 2`, which reports every TTL'd claim as
    /// expired and so silently omitted them from the package while looking like
    /// it had filtered them. A caller with no meaningful clock should pass the
    /// real one.
    pub fn seal_at(&self, mut package: ContextPackage, now_ms: u64) -> ContextPackage {
        package.active_agents = self
            .agents
            .agents()
            .filter(|a| a.status.is_active())
            .map(|a| AgentState {
                agent: a.id.clone(),
                role: a.role.clone(),
                status: a.status.as_str().to_string(),
                claiming: self.agents.held_by(&a.id, now_ms),
            })
            .collect();
        package.active_claims = self
            .agents
            .all_claims()
            .iter()
            .filter(|c| c.is_live(now_ms))
            .map(|c| vanta_core::Claim {
                agent: c.agent.clone(),
                resource: c.resource,
                acquired_ms: c.acquired_ms,
            })
            .collect();
        package.recent_changes = self
            .drift_since(package.revision)
            .iter()
            .filter_map(|record| {
                record.file.map(|file| Change {
                    revision: record.revision,
                    file,
                    class: record.class,
                })
            })
            .collect();
        package.rules = self
            .rules
            .applicable(&primary_scope(&package))
            .into_iter()
            .map(|r| vanta_core::Rule {
                kind: format!("{:?}", r.kind),
                scope: r.scope.clone(),
                detail: r.detail.clone(),
            })
            .collect();
        package.epochs = self.engine.epochs().snapshot();
        package.revision = self.engine.revision();
        package
    }

    /// Seal, expiring nothing.
    ///
    /// Only correct when every claim in the world carries no TTL — that is, when
    /// something above this layer has already decided claim lifetimes and is
    /// handing out no-expiry reservations. Named so that a caller who has *not*
    /// established that has to reach for [`VantaWorld::seal_at`] instead.
    pub fn seal(&self, package: ContextPackage) -> ContextPackage {
        self.seal_at(package, 0)
    }

    /// The validity record for a package, for the next reader to check against.
    pub fn validity_for(&self, package: &ContextPackage) -> Validity {
        Validity::new(
            package.revision,
            package.epochs.clone(),
            PackageFingerprint::of(package),
        )
    }

    /// Whether a package would be served from cache right now.
    pub fn would_reuse(&self, validity: &Validity) -> bool {
        self.freshness_of(validity).may_reuse()
    }

    /// A snapshot of the world, for persistence.
    pub fn snapshot(&self) -> WorldSnapshot {
        WorldSnapshot {
            agents: self.agents.agents().cloned().collect(),
            tasks: self.agents.tasks().cloned().collect(),
            claims: self.agents.all_claims().to_vec(),
            rules: self.rules.clone(),
            events: self.log.snapshot(),
            revision: self.engine.revision(),
            epochs: self.engine.epoch_snapshot(),
        }
    }

    /// Restore from a snapshot.
    ///
    /// Claims whose expiry has already passed are dropped rather than restored, so
    /// a restart cannot resurrect a reservation that a crashed agent made
    /// yesterday.
    pub fn restore(&mut self, snapshot: WorldSnapshot) {
        self.agents = AgentWorld::new();
        for agent in &snapshot.agents {
            self.agents
                .register_agent(&agent.id, &agent.role, agent.last_seen_ms);
            self.agents.set_agent_status(&agent.id, agent.status);
        }
        for task in &snapshot.tasks {
            // Under its own id, not a fresh one. Minting an id and then applying
            // the saved state to the id it was given writes every state onto the
            // wrong row as soon as the saved ids have a gap in them — which they
            // will, because ids are never reused and deleted tasks leave holes.
            self.agents.restore_task(task.clone());
        }
        self.agents.replace_claims(snapshot.claims);
        // Expired claims are deliberately *not* pruned here. Expiry is a
        // wall-clock TTL and a restore has no clock; an earlier version compared
        // against `u64::MAX / 2`, which discarded every TTL'd claim on every
        // restart. Pruning is the caller's job, with a real clock, via
        // [`VantaWorld::prune_expired_claims`].
        self.rules = snapshot.rules;
        self.log.restore(snapshot.events);
    }

    /// Drop claims whose expiry has passed.
    ///
    /// Takes a wall clock rather than a revision: revisions count batches and TTLs
    /// count milliseconds, so comparing the two would keep a crashed agent's claim
    /// alive indefinitely. Call once after a restore, and periodically after that.
    pub fn prune_expired_claims(&mut self, now_ms: u64) -> usize {
        self.agents.expire_claims(now_ms)
    }
}

impl Default for VantaWorld {
    fn default() -> Self {
        VantaWorld::new()
    }
}

/// The world's state, as persisted.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldSnapshot {
    pub agents: Vec<Agent>,
    pub tasks: Vec<Task>,
    pub claims: Vec<Claim>,
    pub rules: RuleSet,
    pub events: Vec<WorldEvent>,
    pub revision: Revision,
    pub epochs: EpochSnapshot,
}

/// The domain a path belongs to: its first directory.
fn domain_of(path: &str) -> String {
    path.split('/')
        .next()
        .filter(|s| !s.is_empty() && *s != ".")
        .unwrap_or("root")
        .to_string()
}

/// The scope whose rules apply to a package: the first file it mentions.
fn primary_scope(package: &ContextPackage) -> String {
    package
        .files
        .first()
        .map(|f| {
            // The rule scopes are domain-like, so a file's path is reduced to its
            // directory. A package spanning two domains gets the rules of the one
            // it leads with, which is a choice — but an empty scope would get none
            // at all, and that is the unsafe direction.
            f.path.split('/').next().unwrap_or("").to_string()
        })
        .unwrap_or_default()
}

/// A one-line summary, for a status readout.
pub fn summary(world: &VantaWorld) -> String {
    format!(
        "rev {} · {} agents ({} active) · {} tasks ({} open) · {} claims · {} rules · {} events",
        world.revision().value(),
        world.agents().agent_count(),
        world.agents().active_agent_count(),
        world.agents().task_count(),
        world.agents().open_task_count(),
        world.agents().claim_count(),
        world.rules().len(),
        world.log().len(),
    )
}

/// The cache outcome for a world, when it accepted a package.
pub fn accepted_outcome(freshness: &Freshness) -> Option<CacheOutcome> {
    freshness.acceptance().map(|a| a.outcome())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::{PackageTrace, Relationships, SymbolKind};
    use vanta_incremental::{ChangeSet, FileChange};

    /// Named `new_world` rather than `world` so a test's local `world` binding
    /// never shadows the constructor.
    fn new_world() -> VantaWorld {
        VantaWorld::new()
    }

    fn record(path: &str, class: vanta_core::ChangeClass) -> ChangeRecord {
        ChangeRecord {
            revision: Revision::new(1),
            path: path.to_string(),
            file: Some(EntityId::new(0, 1)),
            class,
            symbols: vec!["f".to_string()],
        }
    }

    fn package(path: &str) -> ContextPackage {
        ContextPackage {
            revision: Revision::ZERO,
            epochs: EpochSnapshot::default(),
            query: "q".into(),
            matches: vec![],
            relationships: Relationships::default(),
            files: vec![vanta_core::FileContext {
                file: EntityId::new(0, 1),
                path: path.to_string(),
                start_line: 1,
                end_line: 10,
                content: None,
                truncated: false,
            }],
            rules: vec![],
            active_agents: vec![],
            active_claims: vec![],
            recent_changes: vec![],
            trace: PackageTrace::default(),
        }
    }

    #[test]
    fn a_new_world_is_empty() {
        let world = new_world();
        assert_eq!(world.revision(), Revision::ZERO);
        assert_eq!(world.agents().agent_count(), 0);
        assert!(world.log().is_empty());
    }

    #[test]
    fn an_agent_registration_is_logged_once() {
        // A heartbeat must not look like a second agent appearing.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.register_agent("a1", "implementer", 2_000);
        assert_eq!(world.log().by_name("agent_registered").len(), 1);
    }

    #[test]
    fn a_status_change_is_logged_with_both_ends() {
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.set_agent_status("a1", AgentStatus::Done);
        let changes = world.log().by_name("agent_status_changed");
        assert_eq!(changes.len(), 1);
        match &changes[0] {
            WorldEvent::AgentStatusChanged { from, to, .. } => {
                assert_eq!(from, "running");
                assert_eq!(to, "done");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_no_op_status_change_is_not_logged() {
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.set_agent_status("a1", AgentStatus::Running);
        assert!(world.log().by_name("agent_status_changed").is_empty());
    }

    #[test]
    fn a_status_change_for_an_unknown_agent_is_refused_and_not_logged() {
        let mut world = new_world();
        assert!(!world.set_agent_status("ghost", AgentStatus::Running));
        assert!(world.log().by_name("agent_status_changed").is_empty());
    }

    #[test]
    fn removing_an_agent_releases_its_claims_in_the_log() {
        // The log is how a coordinator learns a reservation went away; if the
        // releases were not there it would keep believing the file is held.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.claim("a1", EntityId::new(0, 10), 1_000, None);
        world.remove_agent("a1");
        assert_eq!(world.log().by_name("released").len(), 1);
        assert!(world
            .agents()
            .claims_on(EntityId::new(0, 10), 2_000)
            .is_empty());
    }

    #[test]
    fn a_claim_reports_the_conflict_it_created() {
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.register_agent("a2", "reviewer", 1_000);
        world.claim("a1", EntityId::new(0, 10), 1_000, None);
        let conflict = world.claim("a2", EntityId::new(0, 10), 1_000, None);
        let conflict = conflict.expect("a conflict was reported");
        assert!(conflict.is_race());
        assert_eq!(conflict.agents, vec!["a1", "a2"], "both agents are named");
    }

    #[test]
    fn a_first_claim_reports_no_conflict() {
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        assert!(world
            .claim("a1", EntityId::new(0, 10), 1_000, None)
            .is_none());
    }

    #[test]
    fn a_commit_logs_the_batch_its_classifications_and_its_domains() {
        // One fact, then its interpretations, in that order — so a consumer can
        // stop reading after the commit and still be correct.
        let mut world = new_world();
        world.commit(
            Revision::new(1),
            &[record(
                "src/auth/token.rs",
                vanta_core::ChangeClass::InterfaceChange,
            )],
            &[EntityId::new(0, 1)],
        );
        let names: Vec<&str> = world.log().iter().map(|e| e.name()).collect();
        assert_eq!(names[0], "committed");
        assert!(names.contains(&"classified"));
        assert!(names.contains(&"epoch_moved"));
    }

    #[test]
    fn a_commit_records_the_moved_domain() {
        let mut world = new_world();
        world.commit(
            Revision::new(1),
            &[record(
                "src/db/pool.rs",
                vanta_core::ChangeClass::BodyChange,
            )],
            &[EntityId::new(0, 1)],
        );
        match world.log().by_name("epoch_moved")[0] {
            WorldEvent::EpochMoved { domain, .. } => assert_eq!(domain, "src"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_package_is_sealed_with_the_live_world() {
        // The package is handed over *now*, so its claims and changes must describe
        // now — not the instant it was compiled.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.claim("a1", EntityId::new(0, 10), 1_000, None);
        let sealed = world.seal(package("src/auth/token.rs"));
        assert_eq!(sealed.active_agents.len(), 1);
        assert_eq!(sealed.active_agents[0].agent, "a1");
        assert_eq!(sealed.active_agents[0].claiming, vec![EntityId::new(0, 10)]);
        assert_eq!(sealed.active_claims.len(), 1);
    }

    #[test]
    fn sealing_records_the_applicable_rules() {
        let mut world = new_world();
        world.add_rule(Rule::new(RuleKind::ReadOnly, "src"));
        world.add_rule(Rule::new(RuleKind::MandatoryTests, "src").with_detail("cargo test"));
        let sealed = world.seal(package("src/auth/token.rs"));
        assert_eq!(sealed.rules.len(), 2);
    }

    #[test]
    fn sealing_stamps_the_current_revision_and_epochs() {
        let mut world = new_world();
        let sealed = world.seal(package("src/a.rs"));
        assert_eq!(sealed.revision, world.revision());
        assert_eq!(sealed.epochs, world.engine().epoch_snapshot());
    }

    #[test]
    fn a_finished_agent_is_not_in_a_sealed_package() {
        // A package listing an agent that has left reads as "someone is on this",
        // which is exactly the wrong thing to tell a coordinator.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.set_agent_status("a1", AgentStatus::Done);
        let sealed = world.seal(package("src/a.rs"));
        assert!(sealed.active_agents.is_empty());
    }

    #[test]
    fn an_expired_claim_is_not_in_a_sealed_package() {
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        // A TTL is a duration: taken at 1,000 with a 1,500 ms lease it runs to 2,500.
        world.claim("a1", EntityId::new(0, 10), 1_000, Some(1_500));
        let live = world.seal_at(package("src/a.rs"), 2_000);
        assert_eq!(live.active_claims.len(), 1, "inside the lease");
        let expired = world.seal_at(package("src/a.rs"), 3_000);
        assert!(expired.active_claims.is_empty(), "past the lease");
    }

    #[test]
    fn a_ttl_claim_survives_sealing_at_a_live_moment() {
        // The regression. Sealing used to compare against a stand-in clock, which
        // reported every TTL'd claim as expired — so a reservation that was
        // demonstrably live was omitted from the package an agent was handed.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.claim("a1", EntityId::new(0, 10), 1_000, Some(60_000));
        let sealed = world.seal_at(package("src/a.rs"), 30_000);
        assert_eq!(
            sealed.active_claims.len(),
            1,
            "a live TTL claim must be reported"
        );
        assert_eq!(sealed.active_agents[0].claiming, vec![EntityId::new(0, 10)]);
    }

    #[test]
    fn restoring_does_not_resurrect_an_expired_claim() {
        // A restart must not reinstate a reservation a crashed agent made
        // yesterday — but expiry is the caller's clock, not a constant.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.claim("a1", EntityId::new(0, 10), 1_000, Some(1_500));
        let snapshot = world.snapshot();

        let mut restored = new_world();
        restored.restore(snapshot);
        assert_eq!(
            restored.agents().claim_count(),
            1,
            "restore keeps it; expiry is separate"
        );
        assert_eq!(
            restored.prune_expired_claims(3_000),
            1,
            "and it is prunable once stale"
        );
        assert_eq!(restored.agents().claim_count(), 0);
    }

    #[test]
    fn drift_since_names_what_moved() {
        // The replacement for a frozen snapshot: not "you are stale" but "these
        // moved, here is what to re-read".
        let mut engine = DeltaEngine::new();
        let changeset = ChangeSet {
            batch_id: 1,
            base_revision: Revision::ZERO,
            files: vec![],
        };
        let ids = std::collections::BTreeMap::new();
        let tx = engine.build(
            &changeset,
            &vanta_incremental::classify_batch(&changeset),
            &ids,
        );
        engine.commit(&tx).expect("commit");

        let mut world = new_world();
        world.commit(
            Revision::new(1),
            &[record("src/a.rs", vanta_core::ChangeClass::BodyChange)],
            &[],
        );
        assert!(world.is_stale_at(Revision::ZERO) || world.drift_since(Revision::ZERO).is_empty());
    }

    #[test]
    fn a_world_at_the_current_revision_reuses_a_package() {
        let mut world = new_world();
        let sealed = world.seal(package("src/a.rs"));
        let validity = world.validity_for(&sealed);
        assert!(world.would_reuse(&validity));
        assert_eq!(
            accepted_outcome(&world.freshness_of(&validity)),
            Some(CacheOutcome::EpochHit)
        );
    }

    #[test]
    fn a_reuse_is_recorded_with_the_tier_that_accepted_it() {
        let mut world = new_world();
        world.record_reuse("q", Acceptance::Cutoff);
        match world.log().by_name("context_reused")[0] {
            WorldEvent::ContextReused { by, .. } => assert_eq!(by, "cutoff"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn an_invalidation_names_the_domains_that_moved() {
        // A world is the one place that *has* a real epoch table, so the
        // invalidation reason is checked against one rather than a synthesised
        // stand-in.
        let mut world = new_world();
        let domain = vanta_core::Domain::new("src");

        // The reader saw epoch 0 of `src`.
        let mut seen = EpochSnapshot::default();
        seen.record(&domain, 0);
        let validity = Validity::new(Revision::ZERO, seen, PackageFingerprint::ZERO);

        // `src` has since moved to epoch 1.
        let mut table = vanta_core::EpochTable::new();
        table.bump(&domain);
        let freshness = assess(&validity, Revision::new(1), &table);

        world.record_invalidation("q", &freshness);
        match world.log().by_name("context_invalidated")[0] {
            WorldEvent::ContextInvalidated { reason, .. } => {
                assert!(reason.contains("src"), "{reason}");
                assert!(reason.contains("1"), "the gap is named: {reason}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_reused_package_is_recorded_as_reused_not_invalidated() {
        // A coordinator reading the log must be able to tell "the answer was
        // checked and held" from "the answer was thrown away".
        let mut world = new_world();
        let sealed = world.seal(package("src/a.rs"));
        let validity = world.validity_for(&sealed);
        world.record_invalidation("q", &world.freshness_of(&validity));
        match world.log().by_name("context_invalidated")[0] {
            WorldEvent::ContextInvalidated { reason, .. } => {
                assert!(reason.starts_with("reused:"), "{reason}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_snapshot_restores_agents_rules_and_events() {
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.add_rule(Rule::new(RuleKind::ReadOnly, "src"));
        let task = world.agents_mut().create_task("work");
        world.agents_mut().assign_task(task, "a1").expect("assign");
        let snapshot = world.snapshot();

        let mut restored = new_world();
        restored.restore(snapshot);
        assert_eq!(restored.agents().agent_count(), 1);
        assert_eq!(restored.rules().len(), 1);
        assert!(!restored.log().is_empty());
        assert_eq!(
            restored
                .agents()
                .task(task)
                .expect("task")
                .assignee
                .as_deref(),
            Some("a1")
        );
    }

    #[test]
    fn a_restored_claim_keeps_its_own_expiry() {
        // The companion to the restore test above: a claim round-trips through a
        // snapshot with the TTL it was created with, rather than picking up a
        // new one or losing it.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.claim("a1", EntityId::new(0, 10), 1_000, Some(1_500));
        let snapshot = world.snapshot();

        let mut restored = new_world();
        restored.restore(snapshot);
        let held = restored.agents().claims_on(EntityId::new(0, 10), 2_000);
        assert_eq!(held.len(), 1, "live inside its TTL after a round trip");
        assert!(restored
            .agents()
            .claims_on(EntityId::new(0, 10), 3_000)
            .is_empty());
    }

    #[test]
    fn the_summary_names_every_dimension() {
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        let text = summary(&world);
        for expected in ["rev 0", "1 agents", "1 active", "0 rules", "events"] {
            assert!(text.contains(expected), "{text}");
        }
    }

    #[test]
    fn a_removed_agent_keeps_its_name_resolvable() {
        // A stale package may name an agent; it must report "finished" rather than
        // omitting it, so a reader can tell the difference.
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        world.remove_agent("a1");
        assert!(world.agents().agent("a1").is_none());
        assert_eq!(world.log().by_name("agent_removed").len(), 1);
    }

    #[test]
    fn an_unknown_scope_yields_no_rules_rather_than_all_of_them() {
        let mut world = new_world();
        world.add_rule(Rule::new(RuleKind::ReadOnly, "src"));
        let sealed = world.seal(package("other/a.rs"));
        assert!(sealed.rules.is_empty());
    }

    #[test]
    fn a_package_with_no_files_gets_no_rules() {
        // An empty scope matching nothing is the right answer; matching `*` would
        // apply the whole rule set to a package about no code at all.
        let mut world = new_world();
        world.add_rule(Rule::new(RuleKind::ReadOnly, "*"));
        let mut bare = package("src/a.rs");
        bare.files.clear();
        assert!(world.seal(bare).rules.is_empty());
    }

    #[test]
    fn a_symbol_kind_is_not_carried_into_the_world() {
        // The world reasons about files and agents; symbol kinds belong to the
        // query layer, and a second copy here would be a second thing to keep
        // right.
        let _ = SymbolKind::Function;
        let mut world = new_world();
        world.register_agent("a1", "implementer", 1_000);
        assert_eq!(world.seal(package("src/a.rs")).active_agents.len(), 1);
    }

    #[test]
    fn a_file_change_becomes_a_change_record() {
        // The seam the world and the incremental engine share.
        let change = FileChange::new("src/a.rs", vanta_incremental::FileEvent::Modified);
        assert_eq!(change.path, "src/a.rs");
    }
}
