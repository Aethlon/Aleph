# Aleph Crews — hierarchical goals, branch isolation, leases, revision-aware tests, filtered worlds, handoffs

This document describes the Aleph crew goal layer: a bounded **goal tree** in
which every node can isolate itself on its **own git branch**, declare
**dependencies** on other goals, own files through **leases**, record
**revision-aware test runs**, be inspected through **filtered world queries**,
and transfer work between crew members with **handoff packages**.

All of it is implemented in Rust inside the desktop crate, under
`apps/desktop/src-tauri/src/world/`:

| Module | Owns |
|---|---|
| `world/crews.rs` | Goal tree, dependencies, branch isolation, session binding, write-isolation hook, tool dispatch (`crew_goal_*`, `crew_world`, …) |
| `world/leases.rs` | Exclusive file ownership leases (`haru_aleph_file_leases`) |
| `world/revisions.rs` | Revision-aware test runs (`haru_aleph_test_runs`) |
| `world/handoffs.rs` | Handoff packages (`haru_aleph_handoffs`) |
| `world.rs` | Filtered world queries (`world_query`), world-board integration |

Durable state lives in the **user-global** HARU database
(`global/haru.db`) in additive `haru_aleph_*` tables. Every `*_conn` function
takes a `rusqlite::Connection` directly, so the entire model is unit-tested
against an in-memory database — no Tauri handle, no app state, no git required.

## 1. Hierarchical goals with branch isolation

`crew_goal_create` creates a goal node:

```json
{ "goal": "Add refresh-token rotation to the auth service",
  "dir": "C:/work/haru",
  "definition_of_done": ["tokens rotate on use", "tests cover replay"],
  "depends_on": ["goal-<uuid>"],
  "parent_id": "goal-<uuid>" }
```

* **Hierarchy** — `parent_id` links a goal under another; `root_id` + `depth`
  are derived and depth is bounded to 6. A child must share its parent's
  project `dir` (it may omit `dir` and inherit it).
* **Branch isolation** — with `isolate: true` (the default) creation reuses the
  existing per-thread worktree machinery (`agent::worktree::harness_worktree_create`,
  keyed by the goal id), so the goal gets its own branch and checkout
  (`branch`, `worktree_dir`, `base_sha` recorded on the goal). An isolated
  child branches from its **parent's branch** when the parent has one.
  If the directory is not a trusted git repo, creation still succeeds and the
  goal records an `isolation_note` — isolation degrades, it never fails the goal.
* **Statuses** — `pending | ready | blocked | in_progress | completed | failed |
  cancelled`. Transitions are validated (`update_goal_conn::allowed_transition`);
  `completed`/`cancelled` are terminal.

## 2. Dependencies

`depends_on` is a list of goal ids validated at create/update time:

* Missing targets are refused; self-deps and **cycles** are refused
  (`would_cycle` walks the dependency graph).
* A goal with unfinished dependencies is created **`blocked`** and cannot:
  * move to `in_progress` or `completed` (`crew_goal_update` refuses with the
    unmet dependency list),
  * acquire file leases (`crew_lease_acquire` refuses),
  * be written to (the write-isolation hook refuses — see §3).
* Completing a dependency **unblocks** dependents automatically
  (`unblock_dependents_conn`) — `blocked -> ready` when every dependency is
  `completed`. The completion response reports which goals were unblocked.
* Dependency edits (`add_depends_on` / `remove_depends_on` on
  `crew_goal_update`) re-evaluate `ready`/`blocked` and refuse cycles.

## 3. File ownership leases (and how isolation is enforced)

`crew_lease_acquire` grants an **exclusive, time-bounded lease** over a
project-relative path to a goal (default TTL 30 min, max 24 h, cap 64 paths per
call). Leases are **branch-independent**: the key is the normalized
`<project dir>/<path>`, so two goals on separate worktrees of the same project
still contend for the same file. Acquire is **atomic** — any conflict refuses
the whole request and names the holder. A directory lease (`src/auth`) covers
the files beneath it (`resources_overlap` at segment boundaries). Expired
leases are ignored on read and reaped on write.

Enforcement happens in `swarm::tools::run_tool_with_meta`, which every routed
tool call funnels through. Before `write_to_file | edit_file | apply_patch |
edit_lines | apply_multi_patch` (including the same tools called *inside* Code
Mode) it calls `world::crews::check_write_isolation`:

1. The calling session must be **bound to a goal** (see below). Unbound
   sessions — ordinary agents — are untouched.
2. A goal that is `blocked`, `completed`, `failed` or `cancelled` may not write.
3. A path leased to a **different** goal (or covered by that goal's directory
   lease) is refused, naming the holder.
4. Once a goal holds **any** lease it may only write paths covered by its own
   leases — ownership becomes a strict allowlist.

**Session binding** is in-memory (`crews::bind_session_to_goal`). Any crew tool
that names a `goal_id` (`crew_goal_update`, `crew_lease_acquire`,
`crew_test_report`, `crew_handoff_create`, …) binds the calling session to that
goal, so the agent that asked for ownership is then governed by it.
`crew_goal_update` also accepts an explicit `session_id`.

Completing, failing or cancelling a goal releases all of its leases.

## 4. Revision-aware tests

The test *runner* is unchanged (`run_command`). `crew_test_report` records the
result **against the goal checkout's git state**:

* `revision` — `git rev-parse HEAD` of the goal's worktree (or dir).
* `dirty_hash` — SHA-256 over `git status --porcelain` + `git diff` +
  `git diff --cached`, so any uncommitted content change changes the hash.

`crew_test_status` compares each command's latest run against the checkout's
*current* state and reports per command: `fresh`, `stale_reason`
(`"revision changed"` / `"working tree changed"` / `"run was recorded without a
revision"`), `stale_commands`, `failing_commands`, and `all_fresh` (false when
the history is empty — unverified is not fresh).

`crew_goal_update status=completed` stamps the goal with the checkout revision
and returns the test status alongside it, so a completion reply can never hide
a stale or missing test result (it reports; it does not block — the caller
decides whether that completion counts).

## 5. Filtered world queries

`crew_world` is a read-only query over the existing harness world
(`world_snapshot`: sessions + DAGs) **plus** the crew layer (goals, leases,
per-goal test status, handoffs), scoped by any of:

| Filter | Meaning |
|---|---|
| `dir` | Project directory (also matches sessions running in worktrees of goals in that dir) |
| `goal_id` | The goal **and its descendant subtree**, plus its sessions/dags/leases/tests/handoffs |
| `branch` | Goals on one isolated branch and their activity |
| `bot_id` | Goals owned by, sessions run by, or handoffs to/from one crew member |
| `status` | Rows whose status equals the value (goals, sessions, DAGs, handoffs) |
| `kinds` | Subset of `sessions, dags, goals, leases, tests, handoffs` |

The pure filter step (`world::assemble_world_query`) is unit-tested without a
Tauri handle. The world **board** (`world_board` tool) also gained a
"Crew goals" section listing active goals, their branch/owner/dependency state
and their leases, next to the router's enforced file claims.

## 6. Handoffs

`crew_handoff_create` packages the state of a goal for another crew member:
`summary`, `files`, `next_steps`, `open_questions`, optional `context`, stamped
with the goal's `branch` and `revision` and the sender (inferred from the crew
session, the goal owner, or the calling agent). Statuses are explicit:

```
pending -> accepted | declined | completed
accepted -> completed | declined
```

Terminal statuses cannot be reopened. `crew_handoff_list` filters by goal, dir,
recipient, sender or status.

## 7. Tools

All twelve tools are implemented in `swarm::tools::run_tool_with_meta`
(dispatched to `world::crews::execute_tool`), declared in
`swarm/llm.rs::default_tool_schemas`, and **deferred** (loaded via
`tool_search`, so they never spend the static schema budget):

`crew_goal_create`, `crew_goal_list`, `crew_goal_update`,
`crew_lease_acquire`, `crew_lease_release`, `crew_lease_list`,
`crew_test_report`, `crew_test_status`, `crew_world`,
`crew_handoff_create`, `crew_handoff_list`, `crew_handoff_update`.

Permissions today: the host gate's unknown-tool fallthrough classifies them as
`Safe` (no side effects — they touch only the crew store, never the working
tree), and the router registers them from the schemas (unknown names default to
a Write effect/Confirm risk, which the host-authorized policy rule allows after
the gate). See §9 for the recommended classifications.

## 8. What this deliberately reuses

* **Worktrees/branches** — `agent::worktree::harness_worktree_create` (the same
  per-thread checkout machinery the harness uses), not a second worktree
  implementation.
* **The Tool Router** — tools execute through the existing router →
  `run_tool_with_meta` pipeline, so schema validation, unknown-tool denial,
  the permission gate and write claims all apply.
* **Resource normalization** — `router::claims::normalize_resource` /
  `resources_overlap` for lease keys, the same vocabulary the router's file
  claims use.
* **Crew identity** — `agent::bots::crew_session_context` (bot id, thread, dir)
  for owner inference; crew sessions keep their existing tool policies.
* **The world** — `world_snapshot` / the world board; the crew layer is added
  to it, not parallel to it.
* **git** — `crate::git::git_command` for revisions and fingerprints.

## 9. Integration needs (not done in this change)

This change was scoped to `world.rs`, `swarm/tools.rs`, `swarm/llm.rs` and new
nested modules. The following touch files outside that scope and are
**recommended follow-ups**:

1. **Read-only classification** (`agent/permissions.rs::READ_ONLY_TOOLS` and
   `router/policy.rs::READ_ONLY_TOOLS`): add `crew_goal_list`,
   `crew_lease_list`, `crew_test_status`, `crew_world`, `crew_handoff_list`.
   Without this, a Crew member at permission level `ask` is blocked from these
   pure reads (`crew_tool_allowed` consults `is_read_only_tool`).
2. **Router effect classification** (`router/bridge.rs::effect_of`): the new
   tools currently fall through to the unknown-tool default (`Write`). Better:
   reads → `Read`; `crew_goal_create/update`, `crew_lease_*`,
   `crew_handoff_*`, `crew_test_report` → `Write` (durable crew state);
   none of them `Spawn` (they never start runs — that stays with
   `bot_run`/`delegate_task`).
3. **Write-enforcement for `run_command`**: the lease hook covers the five file
   mutation tools (including inside Code Mode). A shell command can still write
   leased files; wiring the lease check into the command classifier (or
   documenting it as advisory, as the Crew safety floor is) belongs to
   `router/policy.rs` / the shell transport.
4. **Board/awareness prompts**: `agent/prompt.rs` and the sub-agent tool lists
   (`swarm/llm.rs::SUB_AGENT_TOOLS`) do not advertise the new tools; they are
   reachable through `tool_search` from the main agent. Adding `crew_world` to
   the editing sub-agent set would let delegated workers respect leases.
5. **UI**: no Tauri commands or frontend views were added. Natural surfaces:
   the Orbit console (goal tree), the Checkpoints/Runs review tab (branches),
   and a crew-board card. `world::world_query` already returns everything a UI
   needs (`world_get_state` remains unchanged).
6. **Telemetry** (`docs/TELEMETRY.md` contract): goal/lease/handoff events are
   not yet emitted; `event_bus::publish("world.crew.*", …)` mirrors would fit
   the existing `world.*` delta pattern.

## 10. Testing

* `world/crews.rs` — goal tree shape, depth bound, dir mismatch, dependency
  blocking/unblocking, missing-dep and cycle refusal, terminal transitions,
  lease exclusivity + expiry + release-on-complete, write-isolation rules
  (other-holder, ownership allowlist, worktree→project key mapping, blocked
  goals), handoff lifecycle, session bindings.
* `world/leases.rs` — path normalization/escapes, directory overlap,
  atomicity, TTL clamping.
* `world/revisions.rs` — latest-run-wins, freshness by revision/dirty hash,
  unverified-is-not-fresh, revision-less runs flagged.
* `world/handoffs.rs` — validation, filters, transitions.
* `world.rs` — filtered world query semantics (subtree scope, branch/bot/
  status/kinds filters) over a synthetic fixture.
* `swarm/llm.rs` — the twelve tools are deferred, declared and typed
  (required-field assertions mirror the existing crew tool tests).

Run them with:

```powershell
cd apps/desktop/src-tauri
cargo test world::
cargo test --lib swarm::llm
```

## 11. Local subscription models (text-only transport)

Crew rooms and members can select **Claude Code · local sign-in (text only)**
(`crew-local-claude`). The official `claude` CLI is launched only to obtain
model text; ARK keeps ownership of all tool execution, permissions, checkpoints,
and verification.

- Requires the native Claude Code binary at `~/.local/bin/claude(.exe)` and an
  existing `claude auth login` session (`authMethod: claude.ai`).
- The client is invoked with `--print --safe-mode --strict-mcp-config
  --disable-slash-commands --no-session-persistence --tools ""`, a temporary
  working directory, and stripped `ANTHROPIC_*`/`CLAUDE_*` environment variables.
  Its response is parsed into the normal ARK turn envelope; requested tools are
  validated against ARK's active schemas before ARK runs them.
- Compaction summaries use the same text-only transport. Non-Crew sessions
  cannot select this provider.
- Codex CLI is intentionally not offered: the installed Codex CLI has no
  tools-off mode, so it cannot satisfy the model-usage-only boundary. It should
  remain disabled until an official tools-off invocation exists.
- The transport is room-scoped (`crew_rooms.rs`) and supports `sonnet`, `opus`,
  `haiku`, or another safe Claude model identifier.

