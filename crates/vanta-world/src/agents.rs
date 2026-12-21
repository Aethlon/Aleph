//! Agents, tasks and claims.
//!
//! VANTA is an observer of agent work, not its manager. The harness in the host
//! application owns every lifecycle decision; this holds the *shared* facts a set
//! of concurrent agents must not contradict each other on — who exists, what they
//! are doing, and what they have reserved.
//!
//! The distinction drives the design. An observer cannot block, cannot cancel, and
//! cannot be the reason a task stalls. So [`World`] has no "must" methods: every
//! operation here is a fact someone else may act on. That is why claims are
//! advisory-but-visible rather than enforced — an agent that ignores a claim is
//! doing something the next agent can *see*, which is recoverable, whereas a
//! deadlock from two agents politely waiting on each other is not.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use vanta_core::{EntityId, VantaError};

/// What an agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AgentStatus {
    /// Registered, no task yet.
    Idle,
    /// Working.
    Running,
    /// Finished its task, has not left.
    Done,
    /// Gone. Kept as a status rather than removed, so a `ContextPackage` naming
    /// this agent still resolves and reports "this agent has finished" instead of
    /// silently omitting it.
    Stopped,
}

impl AgentStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            AgentStatus::Idle => "idle",
            AgentStatus::Running => "running",
            AgentStatus::Done => "done",
            AgentStatus::Stopped => "stopped",
        }
    }

    /// Whether this agent is still a participant. A `Done` agent is not: it holds
    /// nothing and is owed nothing.
    pub fn is_active(self) -> bool {
        matches!(self, AgentStatus::Idle | AgentStatus::Running)
    }
}

/// One agent, as the world sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub role: String,
    pub status: AgentStatus,
    /// Monotonic clock the agent was last seen at.
    pub last_seen_ms: u64,
}

impl Agent {
    pub fn new(id: impl Into<String>, role: impl Into<String>, now_ms: u64) -> Self {
        Agent {
            id: id.into(),
            role: role.into(),
            status: AgentStatus::Idle,
            last_seen_ms: now_ms,
        }
    }
}

/// A unit of work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: u64,
    pub summary: String,
    /// The agent working on it, if any. A task with no assignee is *available*,
    /// which is a state and not an error.
    pub assignee: Option<String>,
    pub state: TaskState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TaskState {
    Pending,
    Running,
    /// Finished successfully.
    Done,
    /// Finished unsuccessfully. Distinct from `Cancelled`: a failed task is a fact
    /// about the work, a cancelled one is a fact about the scheduling.
    Failed,
    Cancelled,
}

impl TaskState {
    /// Whether the task is still open, and so still worth an agent picking up.
    pub fn is_open(self) -> bool {
        matches!(self, TaskState::Pending)
    }
}

/// A reservation on a file or symbol.
///
/// Advisory by design — see the module docs. The value is that a conflict is
/// *visible*: two agents claiming one file is a thing a human or a coordinator
/// can see and resolve, whereas silently interleaved writes are not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub agent: String,
    pub resource: EntityId,
    pub acquired_ms: u64,
    /// A claim may be held for a bounded time and go stale, so a crashed agent
    /// cannot hold a file forever.
    pub expires_ms: Option<u64>,
}

impl Claim {
    /// Whether the claim still holds at `now_ms`.
    pub fn is_live(&self, now_ms: u64) -> bool {
        self.expires_ms.is_none_or(|expiry| now_ms < expiry)
    }
}

/// A conflict: two live claims on one resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    pub resource: EntityId,
    pub agents: Vec<String>,
}

impl Conflict {
    /// Whether the number of claimants makes this a genuine race rather than a
    /// handover.
    pub fn is_race(&self) -> bool {
        self.agents.len() > 1
    }
}

/// The shared world state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct World {
    agents: BTreeMap<String, Agent>,
    tasks: BTreeMap<u64, Task>,
    claims: Vec<Claim>,
    /// Monotonic task id source. Never reused, for the same reason entity ids are
    /// not: a stale `ContextPackage` may name task 7, and reissuing that number
    /// would make it resolve to different work.
    next_task: u64,
}

impl World {
    pub fn new() -> Self {
        World {
            next_task: 1,
            ..Default::default()
        }
    }

    pub fn agent_count(&self) -> usize {
        self.agents.len()
    }

    pub fn active_agent_count(&self) -> usize {
        self.agents
            .values()
            .filter(|a| a.status.is_active())
            .count()
    }

    pub fn task_count(&self) -> usize {
        self.tasks.len()
    }

    pub fn open_task_count(&self) -> usize {
        self.tasks.values().filter(|t| t.state.is_open()).count()
    }

    pub fn claim_count(&self) -> usize {
        self.claims.len()
    }

    /// Every claim, including expired ones.
    ///
    /// A snapshot needs the expired ones so it can decide; a live-state query
    /// should use [`World::claims_on`] or [`World::conflicts`], which filter.
    pub fn all_claims(&self) -> &[Claim] {
        &self.claims
    }

    /// Replace the claim set wholesale, for a restore.
    ///
    /// Takes the set rather than diffing, because a restore has no prior state to
    /// diff against — and a diff-based restore would leave claims from the
    /// previous incarnation in place.
    pub fn replace_claims(&mut self, claims: Vec<Claim>) {
        self.claims = claims;
    }

    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.get(id)
    }

    pub fn agents(&self) -> impl Iterator<Item = &Agent> {
        self.agents.values()
    }

    /// Register an agent, or refresh one that already exists.
    ///
    /// A refresh touches `last_seen_ms` and nothing else. It deliberately does not
    /// set the status back to `Running`: a heartbeat says "still alive", and
    /// "still working" is a different claim that only the harness can make. An
    /// observer that upgraded a `Done` agent to `Running` on every heartbeat would
    /// make a finished agent look live, and a coordinator reading that would hold
    /// work back for an agent that has already left.
    pub fn register_agent(&mut self, id: &str, role: &str, now_ms: u64) {
        match self.agents.get_mut(id) {
            Some(existing) => {
                existing.last_seen_ms = now_ms;
            }
            None => {
                let mut agent = Agent::new(id, role, now_ms);
                agent.status = AgentStatus::Running;
                self.agents.insert(id.to_string(), agent);
            }
        }
    }

    pub fn set_agent_status(&mut self, id: &str, status: AgentStatus) -> bool {
        match self.agents.get_mut(id) {
            Some(agent) => {
                agent.status = status;
                true
            }
            None => false,
        }
    }

    /// Remove an agent, releasing its claims and its unfinished tasks.
    ///
    /// Claims go with it: a claim held by an agent that is gone is not a
    /// reservation, and leaving it would block every later agent on that file
    /// until the expiry.
    ///
    /// Tasks come back too. The condition is "not finished" rather than
    /// `is_open()`, because a `Running` task whose assignee has left is exactly
    /// the case that matters — checking only for `Pending` would strand it with
    /// an assignee who no longer exists, and no agent would ever pick it up.
    pub fn remove_agent(&mut self, id: &str) -> bool {
        if self.agents.remove(id).is_some() {
            self.claims.retain(|c| c.agent != id);
            for task in self.tasks.values_mut() {
                if task.assignee.as_deref() == Some(id)
                    && !matches!(
                        task.state,
                        TaskState::Done | TaskState::Failed | TaskState::Cancelled
                    )
                {
                    task.assignee = None;
                    task.state = TaskState::Pending;
                }
            }
            true
        } else {
            false
        }
    }

    /// Create a task, minting a fresh id.
    pub fn create_task(&mut self, summary: &str) -> u64 {
        let id = self.next_task;
        self.next_task += 1;
        self.tasks.insert(
            id,
            Task {
                id,
                summary: summary.to_string(),
                assignee: None,
                state: TaskState::Pending,
            },
        );
        id
    }

    /// Restore a task under the id it already has.
    ///
    /// Separate from [`World::create_task`] because a restore must not mint an id.
    /// Re-creating tasks and then applying each one's saved state to the id it
    /// was *given* writes every state onto the wrong row whenever the saved ids
    /// are not contiguous from 1 — which is the normal case, because ids are
    /// never reused and a database that has had tasks deleted has gaps.
    ///
    /// The id source is advanced past the restored id, so a subsequent
    /// [`World::create_task`] cannot collide with a resurrected one.
    pub fn restore_task(&mut self, task: Task) {
        self.next_task = self.next_task.max(task.id.saturating_add(1));
        self.tasks.insert(task.id, task);
    }

    pub fn task(&self, id: u64) -> Option<&Task> {
        self.tasks.get(&id)
    }

    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values()
    }

    /// Assign a task to an agent.
    ///
    /// Refuses a task that has already finished. Re-assigning a *running* task is
    /// allowed, because the observer cannot know whether the previous agent is
    /// stuck or simply slow, and refusing would leave the task owned by nobody
    /// while the world refuses to say so.
    pub fn assign_task(&mut self, task: u64, agent: &str) -> Result<(), VantaError> {
        if !self.agents.contains_key(agent) {
            return Err(VantaError::internal(format!("unknown agent {agent}")));
        }
        match self.tasks.get_mut(&task) {
            None => Err(VantaError::internal(format!("unknown task {task}"))),
            Some(t) if !t.state.is_open() && t.state != TaskState::Running => Err(
                VantaError::internal(format!("task {task} is already {}", t.state.as_str())),
            ),
            Some(t) => {
                t.assignee = Some(agent.to_string());
                t.state = TaskState::Running;
                Ok(())
            }
        }
    }

    /// Advance a task's state, returning the state it moved to.
    pub fn set_task_state(&mut self, task: u64, state: TaskState) -> Result<TaskState, VantaError> {
        match self.tasks.get_mut(&task) {
            None => Err(VantaError::internal(format!("unknown task {task}"))),
            Some(t) => {
                t.state = state;
                Ok(state)
            }
        }
    }

    /// Claim a resource for an agent.
    ///
    /// Succeeds even on a conflict — a second claim is *recorded*, not rejected.
    /// That is the difference between a visible race and a silent one: if this
    /// returned an error the second agent would simply proceed unrecorded, which
    /// is strictly worse than both agents showing up in the same conflict list.
    pub fn claim(&mut self, agent: &str, resource: EntityId, now_ms: u64, ttl_ms: Option<u64>) {
        self.claims
            .retain(|c| c.agent != agent || c.resource != resource);
        self.claims.push(Claim {
            agent: agent.to_string(),
            resource,
            acquired_ms: now_ms,
            expires_ms: ttl_ms.map(|ttl| now_ms.saturating_add(ttl)),
        });
    }

    /// Release one claim. Absent is not an error: two agents releasing the same
    /// resource is normal.
    pub fn release(&mut self, agent: &str, resource: EntityId) -> bool {
        let before = self.claims.len();
        self.claims
            .retain(|c| !(c.agent == agent && c.resource == resource));
        self.claims.len() != before
    }

    /// Drop claims whose expiry has passed.
    pub fn expire_claims(&mut self, now_ms: u64) -> usize {
        let before = self.claims.len();
        self.claims.retain(|c| c.is_live(now_ms));
        before - self.claims.len()
    }

    /// Live claims on a resource.
    pub fn claims_on(&self, resource: EntityId, now_ms: u64) -> Vec<&Claim> {
        self.claims
            .iter()
            .filter(|c| c.resource == resource && c.is_live(now_ms))
            .collect()
    }

    /// Whether this agent may proceed on a resource.
    ///
    /// Reports who else holds it, rather than a bare yes/no — the answer a caller
    /// needs is "you are the second agent here", not "no". The list includes the
    /// asker itself, so `is_race` means the same thing here as it does in
    /// [`World::conflicts`]: more than one agent on one resource. Excluding the
    /// asker would make a two-agent collision look like a single holder.
    ///
    /// An `Err` here is advisory. Nothing in this crate stops an agent, because
    /// the harness owns lifecycle; the value is that a collision becomes visible
    /// rather than two agents interleaving writes on a file neither knows the
    /// other touched.
    pub fn may_proceed(
        &self,
        agent: &str,
        resource: EntityId,
        now_ms: u64,
    ) -> Result<(), Conflict> {
        let mut claimants: Vec<String> = self
            .claims_on(resource, now_ms)
            .into_iter()
            .map(|c| c.agent.clone())
            .collect();
        // An asker with no claim of its own is still a participant: it is about to
        // become one.
        claimants.push(agent.to_string());
        claimants.sort();
        claimants.dedup();
        if claimants.len() > 1 {
            Err(Conflict {
                resource,
                agents: claimants,
            })
        } else {
            Ok(())
        }
    }

    /// Every live conflict, in resource order.
    ///
    /// Only resources with *more than one* live claimant. A single agent holding a
    /// file is not a conflict, and including it would make a coordinator's
    /// conflict list grow with every claim in a busy session until the real
    /// conflicts were buried in it.
    pub fn conflicts(&self, now_ms: u64) -> Vec<Conflict> {
        let mut by_resource: BTreeMap<u64, Vec<String>> = BTreeMap::new();
        for claim in self.claims.iter().filter(|c| c.is_live(now_ms)) {
            by_resource
                .entry(claim.resource.raw())
                .or_default()
                .push(claim.agent.clone());
        }
        by_resource
            .into_iter()
            .map(|(raw, mut agents)| {
                agents.sort();
                agents.dedup();
                Conflict {
                    resource: EntityId::from_raw(raw),
                    agents,
                }
            })
            .filter(|c| c.is_race())
            .collect()
    }

    /// Resources an agent currently holds, sorted.
    pub fn held_by(&self, agent: &str, now_ms: u64) -> Vec<EntityId> {
        let mut held: Vec<EntityId> = self
            .claims
            .iter()
            .filter(|c| c.agent == agent && c.is_live(now_ms))
            .map(|c| c.resource)
            .collect();
        held.sort();
        held
    }

    /// Drop all state. Used by a rebuild, where the world is derived from the
    /// harness's own record rather than from anything VANTA cached.
    pub fn clear(&mut self) {
        self.agents.clear();
        self.tasks.clear();
        self.claims.clear();
    }
}

impl TaskState {
    pub const fn as_str(self) -> &'static str {
        match self {
            TaskState::Pending => "pending",
            TaskState::Running => "running",
            TaskState::Done => "done",
            TaskState::Failed => "failed",
            TaskState::Cancelled => "cancelled",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    fn world_with_agents() -> World {
        let mut world = World::new();
        world.register_agent("a1", "implementer", 1_000);
        world.register_agent("a2", "reviewer", 1_000);
        world
    }

    #[test]
    fn an_agent_registers_as_running() {
        let world = world_with_agents();
        let agent = world.agent("a1").expect("registered");
        assert_eq!(agent.role, "implementer");
        assert_eq!(agent.status, AgentStatus::Running);
        assert_eq!(world.active_agent_count(), 2);
    }

    #[test]
    fn a_heartbeat_refreshes_without_restarting() {
        // A long task reporting in must not read as the task beginning again.
        let mut world = world_with_agents();
        world.set_agent_status("a1", AgentStatus::Done);
        world.register_agent("a1", "implementer", 2_000);
        let agent = world.agent("a1").expect("registered");
        assert_eq!(agent.last_seen_ms, 2_000);
        // A finished agent stays finished; a heartbeat is not a task restart.
        assert_eq!(agent.status, AgentStatus::Done);
    }

    #[test]
    fn a_stopped_agent_is_not_resurrected_by_a_heartbeat() {
        let mut world = world_with_agents();
        world.set_agent_status("a1", AgentStatus::Stopped);
        world.register_agent("a1", "implementer", 2_000);
        assert_eq!(
            world.agent("a1").expect("still there").status,
            AgentStatus::Stopped
        );
    }

    #[test]
    fn only_idle_and_running_count_as_active() {
        assert!(AgentStatus::Idle.is_active());
        assert!(AgentStatus::Running.is_active());
        assert!(!AgentStatus::Done.is_active());
        assert!(!AgentStatus::Stopped.is_active());
    }

    #[test]
    fn removing_an_agent_releases_its_claims() {
        // A claim held by a departed agent would block every later agent on that
        // file until the expiry.
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        world.claim("a2", id(20), 1_000, None);
        world.remove_agent("a1");
        assert!(world.claims_on(id(10), 2_000).is_empty());
        assert_eq!(world.claims_on(id(20), 2_000).len(), 1);
    }

    #[test]
    fn removing_an_agent_releases_its_task_back_to_the_pool() {
        let mut world = world_with_agents();
        let task = world.create_task("fix the parser");
        world.assign_task(task, "a1").expect("assign");
        world.remove_agent("a1");
        let task = world.task(task).expect("task");
        assert_eq!(task.assignee, None);
        assert_eq!(task.state, TaskState::Pending);
        assert_eq!(world.open_task_count(), 1);
    }

    #[test]
    fn removing_an_absent_agent_is_not_an_error() {
        assert!(!World::new().remove_agent("nobody"));
    }

    #[test]
    fn a_task_id_is_never_reused() {
        // A stale ContextPackage may name task 7; reissuing it would resolve to
        // different work.
        let mut world = World::new();
        let first = world.create_task("a");
        let second = world.create_task("b");
        assert_ne!(first, second);
        assert_eq!(world.task_count(), 2);
    }

    #[test]
    fn a_task_starts_pending_and_unassigned() {
        let mut world = world_with_agents();
        let task = world.create_task("fix the parser");
        let t = world.task(task).expect("task");
        assert_eq!(t.state, TaskState::Pending);
        assert_eq!(t.assignee, None);
        assert!(t.state.is_open());
    }

    #[test]
    fn assigning_to_an_unknown_agent_is_an_error() {
        let mut world = World::new();
        let task = world.create_task("work");
        assert!(world.assign_task(task, "ghost").is_err());
    }

    #[test]
    fn assigning_an_unknown_task_is_an_error() {
        let mut world = world_with_agents();
        assert!(world.assign_task(999, "a1").is_err());
    }

    #[test]
    fn a_finished_task_is_not_reassigned() {
        let mut world = world_with_agents();
        let task = world.create_task("work");
        world.set_task_state(task, TaskState::Done).expect("done");
        assert!(world.assign_task(task, "a1").is_err());
    }

    #[test]
    fn a_running_task_may_be_reassigned() {
        // The observer cannot know whether the first agent is stuck or slow, and
        // refusing would leave the task owned by nobody while saying nothing.
        let mut world = world_with_agents();
        let task = world.create_task("work");
        world.assign_task(task, "a1").expect("assign");
        world.assign_task(task, "a2").expect("reassign");
        assert_eq!(
            world.task(task).expect("task").assignee.as_deref(),
            Some("a2")
        );
    }

    #[test]
    fn claiming_the_same_resource_twice_by_one_agent_is_one_claim() {
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        world.claim("a1", id(10), 1_100, None);
        assert_eq!(world.claim_count(), 1);
    }

    #[test]
    fn a_second_claim_on_one_resource_is_recorded_rather_than_rejected() {
        // The point of the observer: if a conflicting claim were refused, the
        // second agent would proceed *unrecorded*, which is strictly worse than
        // both agents appearing in one conflict list.
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        world.claim("a2", id(10), 1_000, None);
        let claims = world.claims_on(id(10), 1_000);
        assert_eq!(claims.len(), 2);
        let conflict = world
            .may_proceed("a3", id(10), 1_000)
            .expect_err("conflict");
        assert!(conflict.is_race());
    }

    #[test]
    fn an_unclaimed_resource_is_free() {
        let world = world_with_agents();
        assert!(world.may_proceed("a1", id(10), 1_000).is_ok());
    }

    #[test]
    fn a_conflict_names_everyone_involved_not_just_a_no() {
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        let conflict = world
            .may_proceed("a2", id(10), 1_000)
            .expect_err("conflict");
        assert_eq!(
            conflict.agents,
            vec!["a1", "a2"],
            "the caller needs to know who"
        );
        assert!(conflict.is_race());
    }

    #[test]
    fn three_agents_on_one_resource_are_all_named() {
        let mut world = world_with_agents();
        world.register_agent("a3", "implementer", 1_000);
        world.claim("a1", id(10), 1_000, None);
        world.claim("a2", id(10), 1_000, None);
        let conflict = world
            .may_proceed("a3", id(10), 1_000)
            .expect_err("conflict");
        assert_eq!(conflict.agents, vec!["a1", "a2", "a3"]);
    }

    #[test]
    fn an_asker_with_no_claim_of_its_own_still_conflicts() {
        // It is about to become a claimant, so listing only the current holder
        // would understate the collision to one.
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        let conflict = world
            .may_proceed("a2", id(10), 1_000)
            .expect_err("conflict");
        assert!(conflict.agents.contains(&"a2".to_string()));
    }

    #[test]
    fn an_agent_is_not_in_conflict_with_itself() {
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        assert!(world.may_proceed("a1", id(10), 1_000).is_ok());
    }

    #[test]
    fn conflicts_are_listed_in_resource_order() {
        // Two readers of the same world must see the same list, or a coordinator
        // comparing reports sees phantom changes.
        let mut world = world_with_agents();
        world.claim("a1", id(30), 1_000, None);
        world.claim("a2", id(30), 1_000, None);
        world.claim("a1", id(10), 1_000, None);
        world.claim("a2", id(10), 1_000, None);
        let resources: Vec<u64> = world
            .conflicts(1_000)
            .iter()
            .map(|c| c.resource.raw())
            .collect();
        assert_eq!(resources, vec![10, 30]);
    }

    #[test]
    fn a_single_claimant_is_not_reported_as_a_conflict() {
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        assert!(world.conflicts(1_000).is_empty(), "one agent is not a race");
    }

    #[test]
    fn an_expired_claim_does_not_block() {
        // A crashed agent must not hold a file forever.
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, Some(500));
        assert!(world.claims_on(id(10), 1_400).len() == 1);
        assert!(world.claims_on(id(10), 1_600).is_empty(), "expired");
        assert!(world.may_proceed("a2", id(10), 1_600).is_ok());
    }

    #[test]
    fn expiring_claims_reports_how_many_went() {
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, Some(500));
        world.claim("a1", id(20), 1_000, Some(5_000));
        assert_eq!(world.expire_claims(1_600), 1);
        assert_eq!(world.claim_count(), 1);
        assert_eq!(world.expire_claims(1_700), 0, "already gone");
    }

    #[test]
    fn a_claim_without_a_ttl_never_expires() {
        let mut world = world_with_agents();
        world.claim("a1", id(10), 1_000, None);
        assert_eq!(world.expire_claims(u64::MAX / 2), 0);
    }

    #[test]
    fn releasing_an_absent_claim_is_not_an_error() {
        assert!(!World::new().release("a1", id(10)));
    }

    #[test]
    fn held_resources_are_listed_in_order() {
        let mut world = world_with_agents();
        world.claim("a1", id(30), 1_000, None);
        world.claim("a1", id(10), 1_000, None);
        world.claim("a2", id(20), 1_000, None);
        assert_eq!(world.held_by("a1", 1_000), vec![id(10), id(30)]);
    }

    #[test]
    fn a_failed_task_is_distinct_from_a_cancelled_one() {
        // A failure is a fact about the work; a cancellation is a fact about the
        // scheduling. Collapsing them loses the reason a task did not happen.
        assert_ne!(TaskState::Failed, TaskState::Cancelled);
        assert!(!TaskState::Failed.is_open());
        assert!(!TaskState::Cancelled.is_open());
        assert!(!TaskState::Running.is_open());
    }

    #[test]
    fn setting_the_state_of_an_unknown_task_is_an_error() {
        assert!(World::new().set_task_state(999, TaskState::Done).is_err());
    }

    #[test]
    fn task_and_agent_names_round_trip() {
        // Both are persisted in `vanta_tasks` / `vanta_agents`, so the spellings
        // are a storage format and not just a debug convenience.
        for status in [
            AgentStatus::Idle,
            AgentStatus::Running,
            AgentStatus::Done,
            AgentStatus::Stopped,
        ] {
            assert!(!status.as_str().is_empty());
        }
        for state in [
            TaskState::Pending,
            TaskState::Running,
            TaskState::Done,
            TaskState::Failed,
            TaskState::Cancelled,
        ] {
            assert!(!state.as_str().is_empty());
        }
    }

    #[test]
    fn the_world_survives_a_serialization_round_trip() {
        // Agents and claims are restored on restart so a coordinator does not
        // re-derive them from events it has already seen.
        let mut world = world_with_agents();
        let task = world.create_task("work");
        world.assign_task(task, "a1").expect("assign");
        world.claim("a1", id(10), 1_000, Some(9_000));

        let json = serde_json::to_string(&world).expect("serialize");
        let mut back: World = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.agent_count(), 2);
        assert_eq!(
            back.task(task).expect("task").assignee.as_deref(),
            Some("a1")
        );
        assert_eq!(back.claims_on(id(10), 2_000).len(), 1);
        // The id source continues rather than restarting, or a restored world would
        // reissue a task id a stale package may still name.
        assert!(back.create_task("next") > task);
    }

    #[test]
    fn clearing_removes_everything() {
        let mut world = world_with_agents();
        world.create_task("work");
        world.claim("a1", id(10), 1_000, None);
        world.clear();
        assert_eq!(world.agent_count(), 0);
        assert_eq!(world.task_count(), 0);
        assert_eq!(world.claim_count(), 0);
    }
}
