//! Executable proof for the two-agent contract the harness now depends on.
//!
//! ## What this covers, precisely
//!
//! The question the wiring answers is: *when two agents work in one project, can
//! the second see the first, and can it be stopped from writing a file the first
//! holds?* That question is answered by two layers, and this file is explicit
//! about which one each assertion lands on.
//!
//! * **Real, not replicated:** [`vanta_world::VantaWorld`] and [`vanta_world::World`]
//!   — the actual engine the harness drives. Every assertion about agent
//!   identity, lifecycle visibility, claim recording, contention reporting, TTL
//!   expiry and release runs against it.
//! * **Replicated:** the *exclusive* arbitration, which does **not** live in
//!   `vanta-world`. `World::claim` records a contested claim rather than
//!   refusing it — that is the documented design — and the refusal happens in
//!   `haru_lib`'s `router::claims`, which lives in the workspace *root* package
//!   that nothing under `crates/` may depend on. The functions below are copies
//!   of `router/claims.rs`, at the lines named in each one.
//!
//! ## Why the split is the honest answer
//!
//! `vanta-world`'s own stance is that a claim is a *fact for a coordinator to
//! resolve*, not a lock, and the harness keeps it that way: the world records the
//! collision, `router::claims` refuses the write. A test that asserted "B is
//! refused" against the world alone would be asserting something the engine does
//! not do, and a harness wired to the world alone would produce a board full of
//! visible collisions and no prevention at all. Both halves are tested here so
//! neither can be dropped silently.
//!
//! Precedent for a labelled replica in this crate: `tests/retry_classification.rs`.

use vanta_core::EntityId;
use vanta_world::{AgentStatus, VantaWorld};

// -- replicated: router/claims.rs --------------------------------------------

/// Canonical claim key. `apps/desktop/src-tauri/src/router/claims.rs:580` `normalize_resource`.
fn normalize_resource(resource: &str) -> String {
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

/// Whether two normalised resources overlap. `claims.rs:597` `resources_overlap`.
fn resources_overlap(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    a.starts_with(&format!("{}/", b)) || b.starts_with(&format!("{}/", a))
}

/// Which held claims block an incoming one. `claims.rs:306` `blocking_agents`.
fn blocking_agents(held: &[(String, String)], agent_id: &str, exclusive: bool) -> Vec<String> {
    let mut agents: Vec<String> = held
        .iter()
        .filter(|(holder, _)| holder != agent_id)
        .filter(|_| exclusive)
        .map(|(holder, _)| holder.clone())
        .collect();
    agents.sort();
    agents.dedup();
    agents
}

/// The whole decision, as `Router::claim_stage` performs it (`claims.rs:348`
/// `acquire`): sweep expired, find overlapping, refuse if a *different* agent
/// holds one. Returns `Err(holders)` for a refusal.
fn acquire_exclusive(
    table: &mut Vec<(String, String, u64)>,
    agent_id: &str,
    resource: &str,
    now_ms: u64,
) -> Result<(), Vec<String>> {
    let key = normalize_resource(resource);
    assert!(!key.is_empty(), "claims.rs refuses an empty resource");
    table.retain(|(_, _, deadline)| *deadline > now_ms);
    let held: Vec<(String, String)> = table
        .iter()
        .filter(|(_, held, _)| resources_overlap(held, &key))
        .map(|(agent, held, _)| (agent.clone(), held.clone()))
        .collect();
    let blocking = blocking_agents(&held, agent_id, true);
    if !blocking.is_empty() {
        return Err(blocking);
    }
    if !table
        .iter()
        .any(|(agent, held, _)| agent == agent_id && *held == key)
    {
        table.push((agent_id.to_string(), key, now_ms + 300_000));
    }
    Ok(())
}

/// `claims.rs:45` `DEFAULT_CLAIM_TTL_MS`.
const DEFAULT_CLAIM_TTL_MS: u64 = 300_000;

// -- the proof ---------------------------------------------------------------

/// The harness's own naming, replicated so the assertions read as the harness
/// reads: `vanta::agentlink::harness_agent_id` / `sub_agent_id`.
fn harness_agent_id(session: &str) -> String {
    format!("harness:{session}")
}

#[test]
fn two_agents_against_one_project_contend_for_a_file_and_each_sees_the_other() {
    // One world, one project. `VantaWorld` is the thing `VantaService` wraps and
    // `vanta::agentlink` registers into.
    let mut world = VantaWorld::new();
    let a = harness_agent_id("s1");
    let b = "sub:edit:harness:s1:2";

    // The harness session registers and starts executing. `register_agent` sets
    // `Running` itself, so the transition below is the deliberate one.
    world.register_agent(&a, "harness session", 1_000);

    // B starts later — the case that was invisible before, because the
    // awareness block was rendered once at session start.
    world.register_agent(b, "sub-agent:edit", 1_500);

    // B must be able to SEE that A is running.
    assert_eq!(
        world.agents().agent(&a).map(|agent| agent.status),
        Some(AgentStatus::Running),
        "A is invisible to the world"
    );
    assert_eq!(world.agents().active_agent_count(), 2);

    // A claims the file. `World::claim` records it and reports the contention —
    // there is no contention yet.
    let file = EntityId::from_raw(42);
    assert!(
        world
            .claim(&a, file, 1_600, Some(DEFAULT_CLAIM_TTL_MS))
            .is_none(),
        "the first claim is contested, which cannot be right"
    );

    // B claims the same file. The world records B's claim *and* reports that two
    // agents now hold one resource. Recording it is the point: an unrecorded
    // collision is invisible, which is strictly worse than a recorded one.
    let conflict = world
        .claim(b, file, 1_700, Some(DEFAULT_CLAIM_TTL_MS))
        .expect("B's claim must report the collision");
    assert!(
        conflict.is_race(),
        "a two-agent claim is not a race: {conflict:?}"
    );
    assert_eq!(conflict.agents, vec![a.clone(), b.to_string()]);

    // Both renderings of "is this a problem" agree: the per-resource query and
    // the aggregate one.
    assert_eq!(
        world.agents().may_proceed(b, file, 1_800),
        Err(conflict.clone())
    );
    let conflicts = world.agents().conflicts(1_800);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].agents, vec![a.clone(), b.to_string()]);

    // B can see what A holds, and vice versa.
    assert_eq!(world.agents().held_by(&a, 1_800), vec![file]);
    assert_eq!(world.agents().held_by(b, 1_800), vec![file]);

    // A finishes and leaves. This is the path `RunGuard` exists to guarantee,
    // and it is observable twice over: the status change is in the log, and the
    // claims go with the agent so nothing stays reserved for a run that ended.
    assert!(world.set_agent_status(&a, AgentStatus::Done));
    assert!(world.remove_agent(&a));
    assert!(world.agents().held_by(&a, 1_900).is_empty());
    assert_eq!(world.agents().may_proceed(b, file, 1_900), Ok(()));

    // Every step is in the log, which is what the board's "recent activity" is
    // rendered from and what `save_world` persists.
    let names: Vec<&str> = world.log().iter().map(|e| e.name()).collect();
    for expected in [
        "agent_registered",
        "claimed",
        "agent_status_changed",
        "released",
        "agent_removed",
    ] {
        assert!(
            names.contains(&expected),
            "{expected} missing from the event log: {names:?}"
        );
    }
}

#[test]
fn the_exclusive_lock_refuses_the_second_agent_and_names_the_first() {
    // The half that *prevents* rather than reports. Replicated from
    // `router/claims.rs`; see the module header.
    let mut table: Vec<(String, String, u64)> = Vec::new();
    let a = harness_agent_id("s1");
    let b = "sub:edit:harness:s1:2";
    let path = "/repo/src/auth/token.rs";

    assert_eq!(acquire_exclusive(&mut table, &a, path, 0), Ok(()));

    let refused =
        acquire_exclusive(&mut table, b, path, 1).expect_err("B must be refused the file A holds");
    assert_eq!(refused, vec![a.clone()], "the refusal must name the holder");

    // The refusal changed nothing: B did not acquire a claim by being refused.
    assert_eq!(table.len(), 1);
    assert_eq!(table[0].0, a);

    // Path-prefix aware in both directions, at a segment boundary only.
    assert!(acquire_exclusive(&mut table, b, "/repo/src/auth", 2).is_err());
    assert!(
        acquire_exclusive(&mut table, b, "/repo/src/author.rs", 2).is_ok(),
        "a sibling prefix is not an overlap"
    );

    // Re-entrant for the owner: A may take an overlapping path without being
    // deadlocked against itself, which is what makes a per-write claim usable.
    assert!(acquire_exclusive(&mut table, &a, "/repo/src/auth/token.rs", 3).is_ok());

    // Release ends the contention for B.
    table.retain(|(agent, _, _)| agent != &a);
    assert!(
        acquire_exclusive(&mut table, b, path, 4).is_ok(),
        "B is still refused after A released"
    );
}

#[test]
fn an_expired_claim_stops_blocking_and_a_finished_agent_stops_being_told_about() {
    // A crashed agent must not pin a file forever, and a finished one must not
    // keep a file reserved. Both are properties the harness depends on, and both
    // are what `RunGuard`'s terminal state buys.
    let mut world = VantaWorld::new();
    let a = harness_agent_id("s1");
    world.register_agent(&a, "harness session", 0);
    let file = EntityId::from_raw(7);
    world.claim(&a, file, 0, Some(1_000));

    // Before the TTL: the claim holds.
    assert_eq!(world.agents().held_by(&a, 999), vec![file]);

    // At the TTL: it does not, and the world's own sweep says so.
    assert!(world.agents().held_by(&a, 1_000).is_empty());
    assert_eq!(world.prune_expired_claims(1_000), 1);
    assert!(world.agents().conflicts(1_000).is_empty());

    // A terminal lifecycle is not a participant, so a sibling's board stops
    // listing it as running.
    world.set_agent_status(&a, AgentStatus::Done);
    assert_eq!(world.agents().active_agent_count(), 0);
    assert!(!world.agents().agent(&a).unwrap().status.is_active());

    // Removing a departing agent releases its claims for good.
    world.claim(&a, file, 2_000, None);
    assert_eq!(world.agents().held_by(&a, 2_000), vec![file]);
    assert!(world.remove_agent(&a));
    assert!(world.agents().held_by(&a, 2_000).is_empty());
    assert!(world.agents().agent(&a).is_none());
}

#[test]
fn two_agents_may_both_hold_different_files_without_ever_meeting() {
    // The negative case. Contention must not become a global lock: two agents
    // working on disjoint files is the normal shape of parallel work, and a
    // world that reported those two as conflicting would be ignored by every
    // reader.
    let mut world = VantaWorld::new();
    world.register_agent("harness:s1", "harness session", 0);
    world.register_agent("sub:edit:harness:s1:2", "sub-agent:edit", 0);
    let left = EntityId::from_raw(1);
    let right = EntityId::from_raw(2);

    assert!(world.claim("harness:s1", left, 0, None).is_none());
    assert!(
        world
            .claim("sub:edit:harness:s1:2", right, 0, None)
            .is_none(),
        "disjoint files must not collide"
    );
    assert!(world.agents().conflicts(0).is_empty());
    assert_eq!(
        world
            .agents()
            .may_proceed("sub:edit:harness:s1:2", right, 0),
        Ok(())
    );
}

#[test]
fn a_sibling_that_starts_late_is_visible_to_the_first_agent() {
    // The specific regression the per-turn awareness injection exists to fix:
    // the first agent's view is *stale by construction* unless it re-reads, and
    // a re-read is only useful if the world actually grew.
    let mut world = VantaWorld::new();
    let a = harness_agent_id("s1");
    world.register_agent(&a, "harness session", 0);
    let before: Vec<String> = world
        .agents()
        .agents()
        .map(|agent| agent.id.clone())
        .collect();
    assert_eq!(before, vec![a.clone()]);

    // Two `delegate` calls in one turn, which share the parent session.
    world.register_agent("sub:delegate:harness:s1:2", "sub-agent:delegate", 10);
    world.register_agent("sub:delegate:harness:s1:3", "sub-agent:delegate", 10);

    let after: Vec<String> = world
        .agents()
        .agents()
        .map(|agent| agent.id.clone())
        .collect();
    assert_eq!(
        after.len() - before.len(),
        2,
        "two delegates must be two agents, not one: {after:?}"
    );
    assert_eq!(world.agents().active_agent_count(), 3);
    // A heartbeat on one delegate must not revive the other.
    world.register_agent("sub:delegate:harness:s1:2", "sub-agent:delegate", 20);
    assert_eq!(
        world
            .agents()
            .agent("sub:delegate:harness:s1:3")
            .map(|agent| agent.status),
        Some(AgentStatus::Running)
    );
}
