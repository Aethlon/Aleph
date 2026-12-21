# Aleph vs Dusk, Synara and Orca: how the bots work, and what to change

**Status:** Research note for Aleph (read-only analysis of reference checkouts).
**References:** `ref/dusk`, `ref/synara`, `refs/orca` (Orca lives outside this repo).
**Aleph tree:** current working tree at the time of writing (December 2026).

This note answers three questions:

1. How does each reference product's agent/bot logic actually work?
2. How does Synara handle agents, subagents and agent teams in particular?
3. What does Aleph not have that these products do, and which changes are worth making?

It is a comparison of mechanisms, not a license to copy code. Dusk is source
available under a non-commercial license (PolyForm Noncommercial 1.0.0 per its
earlier README); its ideas must be reimplemented, not copied. Orca and Synara
are MIT-licensed references (Synara's LICENSE credits T3 Tools Inc. and
Emanuele Di Pietro) and still should be treated as design references rather
than vendored code.

> Method: each reference was read from its own tree (Synara through its git
> object database because its working tree is intentionally empty), and Aleph
> claims were verified against source, not against its planning docs. Where a
> claim is an inference it is marked as one.

**Bottom line.** Aleph is not missing agent features in the abstract: it already
has supervision, Crew teams, goal trees, batch swarms, worktrees and
automation. The core things the references have that Aleph does not are
narrower and deeper:

1. a **single durable agent-run contract** where the stored parts, not the
   loop's locals, are the truth (Synara's event-sourced core, Dusk's runtime
   contract);
2. **OS-level isolation** for tool and shell processes (Dusk's bot box);
3. a **server-monitored coordination layer** with a coordinator conversation,
   shared memory/instructions, a health ladder and idempotent recaps (Synara's
   Hubs and Mates);
4. **completion and delivery authority**: dispatch fencing, one report/wake,
   merge proof, and human-only irreversible actions (Orca, Dusk, Synara);
5. **context discipline** that survives long sessions (Dusk's anchored
   compaction, delta replay and cache-stable memory).

The change list in §4 turns those into concrete, testable work.

---

## 1. What each system is

| System | Shape | What it actually owns |
|---|---|---|
| **Dusk** | Electron desktop + Node server, bots-as-contacts | A durable assignment/job tree, engine drivers for many provider CLIs/APIs, tools mounted per turn over MCP, bot memory, rooms and teams |
| **Synara** | Electron shell + React web client + Node server | A durable event-sourced orchestration core, a provider-adapter layer for many coding-agent harnesses, and a layered agent-team model (provider-native subagents → Agent Gateway threads → Hubs → Mates) |
| **Orca** | Desktop agent IDE, worktree-native | Supervised Run → Task → Dispatch workers, each with a real worktree, terminal or structured chat, diff review and remote execution; "bots" that take work from Slack/Linear/GitHub |
| **Aleph** | Tauri 2 desktop + Rust harness + React frontend | Its own Rust agent loop (ARK), a supervision control plane (Task → Dispatch → Message/Gate), Crew rooms/teams/bots, crew goal trees, batch swarms, worktrees, checkpoints, automation, a loopback remote daemon and an Expo mobile app |

The important asymmetry: Dusk and Synara are primarily **harness hosts** (they
operate other coding-agent CLIs/SDKs; Dusk additionally runs its own API loop),
Orca is harness-only, and Aleph owns its **own loop** and connects model
providers directly. That means Aleph should borrow their *control plane and
agent-team semantics*, not their provider adapter layers.

---

## 2. How a bot turn actually works

### 2.1 Dusk: one assignment tree and one scheduler

Dusk's agent layer is a work ledger with a scheduler. Every turn is an
`Assignment` row in a tree, every hand-off is a child row, and one `tick()`
loop admits and dispatches work. Nothing outside `server/runtime` is allowed
to hold work state of its own (`docs/runtime-contract.md:3`).

A turn end to end:

1. A person's message opens a **root assignment** (`Runtime.begin()`), stored
   in one transaction with its `enqueued`/`started` events
   (`server/runtime/runtime.ts:129-145`). A busy thread refuses a second turn.
2. The host runs the engine turn. A model that calls `coordinate_bots` creates a
   **child assignment** through `RuntimeCoordinator.enqueue`, which re-checks
   the parent is running, refuses work back to an ancestor, dedupes the same
   brief, computes the inherited approval level and calls `Runtime.admit`.
3. Admission enforces depth (4), per-root request budgets and level rules in
   one transaction that also increments the root's request counter
   (`runtime.ts:185-228`).
4. On each tick, `dispatchDue()` enforces one turn per conversation, budget and
   host readiness, composes the harness envelope (never model-written),
   delivers the inbox items in the same transaction, and calls the host with an
   `AbortController` (`runtime.ts:330-428`).
5. Settlement is exactly once: the terminal row and event are written, budgets
   renewed, the live turn aborted if needed, and the requester woken with a
   report item (`runtime.ts:656-714`). Invariants assert one report and at most
   one wake per result (`server/runtime/invariants.ts:56-108`).

Modes are `work`, `consult` and `notify`; reply is `resume`, `poll` or `none`.
Approval level is `max(own, inherited)` where inheritance only travels from a
Chief conversation on person/routine origins and is capped by what the engine
supports (`server/runtime/level.ts:12-37`).

The in-process API loop has hard caps: 64 rounds, 200 tool calls, 8
announcement nudges, a repeat guard, a 48 KB turn result budget and screenshot
placeholders (`server/drivers/openai-chat.ts:155-157`,
`server/drivers/chat-repeat-guard.ts`, `chat-turn-budget.ts`).

Restart recovery is the strongest part of the design: a running assignment is
re-parked if it was waiting on input, moved to waiting if children started,
failed as `interrupted` if outward actions are known, and only otherwise rerun
once (`runtime.ts:80-126`). "Expired is never completed" is an asserted
invariant.

### 2.2 Synara

#### 2.2.1 The durable orchestration core

Synara is the only reference here with a full event-sourced agent control
plane, and it is worth understanding before the team layer.

`packages/contracts/src/orchestration.ts` defines the aggregates: a **Thread**
is the durable unit (messages, activities, checkpoints, pending interactions,
a nullable provider **Session**), a **Turn** is one provider turn
(`running | interrupted | completed | error`), and every command/event is a
typed union member carrying `sequence`, `eventId`, aggregate id, `commandId`,
causation/correlation ids and metadata.

The write path (`apps/server/src/orchestration/Layers/OrchestrationEngine.ts`):

1. `dispatch` admits the command into a lane-aware drainable worker
   (`control | user | normal`, capacity 256 with 32 reserved for control so a
   stop never queues behind turn starts).
2. The command is fingerprinted as a canonicalized *intent*
   (`commandFingerprint.ts`; attachments reduced to identities, a fast path for
   streaming deltas), and an existing receipt short-circuits a retry.
3. `decideCommand` (`decider.ts`) is a pure function of the read model +
   command that returns events without sequences. Invariants live in
   `commandInvariants.ts` as typed errors.
4. One SQL transaction appends the event (`sequence` global, `stream_version`
   per aggregate with a unique index), folds it into the in-memory command
   read model, writes the SQL projections through `ProjectionPipeline`, and
   inserts an `accepted` receipt. Same command id with different content is an
   identity collision; invariant failures are stored as permanent `rejected`
   receipts so retries fail identically.
5. After commit, events fan out on a bounded pub/sub; reactors catch up by
   replaying any sequence gap from the event store.
6. `ProjectionSnapshotQuery` is the authoritative read side for RPC and
   subscription recovery, with per-projector cursors and `snapshotSequence`
   fences ("a late query or replay must not roll the client behind a newer live
   sequence; when recovery cannot be proven safe, prefer a fresh snapshot").

Reactors are ordered by `OrchestrationReactor.ts` (Hub output, checkpoints, Git
metadata, runtime ingestion, sidechat expiry, provider commands) and drained in
reverse on shutdown.

The provider boundary is a second durable system. Adapters emit canonical
`ProviderRuntimeEvent`s; these are journaled in `provider_runtime_events`
with a consumer cursor, drained in pages, and converted into orchestration
commands with **deterministic ids derived from the source event**, so replay
re-dispatches the same command and the receipt makes it a no-op rather than a
duplicate. Provider intents are delivered through `orchestration_event_deliveries`
with `inflight | retry | succeeded | dead | uncertain` states and owner leases.
An expired claim whose effect may have reached the provider is marked
`uncertain` and **never replayed** ("External provider command claim expired
without a durable acceptance result; execution was not replayed"). The honest
summary is: at-least-once for durable intents, exactly-once for command
effects, at-most-once for uncertain provider side effects.

Turns are queued durably (`thread.turn-queued` + `queued_turn_promotions` with
lease/claim), steered natively where the provider supports it and otherwise
queued with `preserveQueuedWork`, interrupted through a causally linked event,
and resumed only after precondition checks against the recorded turn.

Checkpointing (`TurnCheckpointCoordinator.ts`) shares per-thread and
per-workspace leases with provider work: a pre-turn baseline per message, live
`provider-diff:` placeholders that never finalize, a final capture/diff on
completion, and a revert path that takes a rescue checkpoint before restoring.

Its costs are real: `ProviderCommandReactor.ts` alone is ~11.4k lines, the
decider is not fully deterministic from durable state (it reads live steer
state), and there are three concurrent sources of live truth (provider runtime,
SQL projections, reactor caches) that must be reconciled.

#### 2.2.2 Four nested agent layers

Synara's "agent thing" is deliberately four different mechanisms, and the docs
keep them separate:

1. **Provider-native subagents** are children inside one provider turn
   (Claude Task/subagents, Codex multi-agent, etc.). Synara projects them into
   real child threads with synthetic ids like
   `subagent:<parent>:<providerThreadId>`; `projection_threads` carries
   `parent_thread_id`, `subagent_agent_id`, `subagent_nickname` and
   `subagent_role` (`Migrations/025_ProjectionThreadsSubagents.ts`). They are
   UI-visible and steerable where the provider supports it
   (`ProviderAdapter.steerSubagent`), but they are not separate Synara tasks,
   worktrees or Git owners.
2. **The Agent Gateway** is an internal, thread-scoped MCP control surface
   injected into supported provider sessions. It lets one task discover
   projects/providers/models, create exact batches of up to 20 ordinary Synara
   threads, wait, read, steer, interrupt, retitle or archive them. Every write
   tool requires an active caller turn; a caller cannot drive a more privileged
   task, and an approval-required orchestrator cannot escalate by creating a
   more privileged worker.
3. **Hubs** are the team layer: one coordinator conversation plus many worker
   threads that share the hub's instructions, memory and Library. Workers run
   in worktrees for repository tasks, in the local workspace otherwise. The
   server, not the model, monitors them: status lines, one summary per request,
   a health scan every minute, stuck-thread nudges and bounded auto-recovery
   (`docs/hubs.md`).
4. **Mates** are Hub-backed personas: `Mate` is layered on a Hub project, with
   scope, autonomy, pinned skills, an engine per chat and per task, and the
   Hub's memory. SynMate is the main mate; specialists are routed by scope.

Mate data model (`packages/contracts/src/mates.ts`): `id` is the Hub
`ProjectId`, `kind` is `main | mate`, plus `name`, `role`, `mascot`,
`instructions`, `pinnedSkills`, `scope { projects: all | ids, paths: globs }`,
`modelSelection`, optional `taskModelSelection`, `autonomy: auto | ask`,
`pinned`, `threadId`, `status` and `revision`. Policy constants:
delegation depth 3, 4 delegations per turn, 2 self-steps per request, 8
parallel tasks by default (1–12), at most 12 concurrent workers.

Persistence is `mate_profiles` (one main enforced by a partial unique index),
`mate_delegations` (chain, from/to thread and turn, brief, source messages,
state, result, report message) and `mate_settings` (`148_SynMate.ts`); Hub work
lives in `project_agent_work_items` / `project_agent_work_requests`
(`128_HubWork.ts`).

**Queue and capacity.** A coordinator can only create workers through the
gateway. `hubWorkService.submit` freezes a plan: source messages must be
original coordinator messages, each task key is normalized and fingerprinted,
and reusing a key with a different plan is refused. Records start `queued`;
a scan loop (1 s active, 30 s idle) reconciles, claims and starts waves of at
most 4 creations. Capacity is claimed atomically in one SQL `UPDATE ... WHERE`:
held slots plus legacy untracked workers must stay under the hub/mate cap, and
mates also share one global cap (`MIN(12, maxParallelTasks)`). Defaults are 8
concurrent / 8 new workers per turn for a project agent, 3 for a new Hub, and
1–8 in the Hub settings.

**Delegation lifecycle.** `MateService.delegate` refuses self-delegation,
paused targets, revisiting a mate in the chain, depth > 3, > 4 delegations per
turn and the self-step cap. The delegation id is a stable digest, so retries
return the same record. If the target's autonomy is `ask`, it waits for a
**Start** card; otherwise a turn starts in the target's coordinator thread and
the tasks it creates carry `delegationTurnId` for attribution.
`evaluateDelegationSettlement` then decides `sent | working | waiting |
settled`: only turns really started by the delegation (or by its reports)
count, a 60 s grace lets the Hub wake the mate to roll results up, and
all-failed turns/items or a failed onward wake settle as failed. One recap per
request is delivered to the asker, idempotently, outside the settle lock.

**Routing.** With no explicit mate id, `resolveMateOwner` scores scope:
project fit 1 for all-project, 2 for explicit membership; path fit requires a
covering glob and scores `1 + specificity`. Highest wins; a tie returns null
and asks the caller to pass a mate id. Ownership is advisory, never a forced
hand-off.

**Approvals and control.** Provider approvals remain the tool gate; mates add
narrow approval rules only for plain exact commands on Codex/Claude. Cross-chat
control passes `assertCallerMayDriveThread`: no driving a more privileged
thread, no worktree-isolated caller proxying a shared-checkout one. A mate can
bypass only when control-without-asking is on and its turn is human-rooted.
Every control stamps "From \<mate\>", and agent text is data, never
authorization.

**Memory.** Hub memory is `MEMORY.md` plus one note per entry, carried into
every mate and task turn. Background capture runs after 2 quiet minutes with
≥3 user messages (or a single explicit preference cue), reads at most 12
messages with a per-mate cursor, excludes declined/credential turns, and keeps
a note only when its quote appears verbatim in a reviewed message, is 8–300
chars, has no secret pattern and does not overlap existing memory. Notes are
append-only with "In the user's words". SynMate's memory is global.

**UI.** `SubagentRunCard` folds adjacent launches from one turn into one
compact card with phase, duration, current action, nested launches, model
label and per-row Message/Background/Stop plus Stop all; `SubagentsDockPane`
is the Environment roster; `ComposerSubagentStrip` shows live subagents above
the composer; `DelegatedThreads` renders gateway-created threads with their
own status and a Review affordance.

**PR and merge proof.** A finished worktree task with commits and no PR gets a
card asking to open one; nothing is pushed until the user presses it, and chat
text cannot authorize it. Once a PR is open, a merge card re-checks head SHA,
base, conflicts, `BEHIND`, `BLOCKED` and merge methods. With Merge proof on,
the whole diff must be readable, checks green on the current head, branch up to
date, and the diff is scanned for red flags (removed/skipped tests, removed
assertions, ignored failures, removed CI test steps, edits outside scope). A
mate never merges; only the user's press does.

**Watches.** A watch is a heartbeat on the mate's chat with a server-checked
gate: `pr-checks`, `branch-head` or `url`. The first check only records a
baseline; a change wakes the model at most 4 times a day; a probe error never
wakes it. A gate never runs a command written by the mate.

#### 2.2.3 The provider layer

Synara does not have a general model loop. It hosts external coding-agent
runtimes through one adapter contract (`ProviderAdapter.ts`) with a declared
capability set (`sessionModelSwitch`, `supportsTurnSteering`,
`supportsForkThroughTurn`, `supportsLiveTurnDiffPatch`, skill/plugin/command
discovery, and so on). The adapter owns the provider's native protocol,
session ids, approvals, tools and resume behavior; orchestration depends only
on capabilities and canonical events.

The adapter surface covers the full agent lifecycle: start/prewarm/stop
session, send/steer turn, start review, interrupt, stop or background a task,
steer a subagent, answer approvals and user-input requests, fork/rollback/
compact, read thread history, list models/agents/skills/commands/plugins,
compose voice, and stream `ProviderRuntimeEvent`s. `ProviderService` is the
session-aware router; per-thread lifecycle locks, a session directory, a
runtime reconciler, a reaper and event-pump health sit around it.

Runtime modes are mapped per provider rather than assumed: Supervised uses
Codex `untrusted` approval with a read-only sandbox, Auto uses `on-request`
with workspace-write and an AI approvals reviewer, Full access uses `never`
with `danger-full-access`. The reviewer is sent explicitly on every start,
resume, fork and turn so a stale auto-review setting cannot stick, and Auto is
only offered where the provider has a native AI-review implementation with a
minimum CLI version (`docs/runtime-modes.md`). This is the cleanest answer in
the four products to "what does the permission mode actually mean".

The rest of Synara's model use is narrow text generation: composer
predictions, PR/commit text, memory review and compaction. It is not an agent
loop.

### 2.3 Orca: bots as identities, orchestration as a fenced job graph

Orca is a worktree-native agent IDE. Its desktop code lives under `src/`
(`src/main`, `src/renderer`, `src/cli`, `src/shared`), with a separate `cloud/`
workspace and a React Native `mobile/` companion.

**Bots are identities, not a second runtime.** A bot is homed in a folder
workspace of a hidden "Bots" project group (`bot-controller.ts`,
`bot-home-workspace.ts`). Its home holds `SOUL.md`, `MEMORY.md` and `memory/`,
and every session in that home is primed with a preamble that defines who it is
and how it works (`bot-home.ts`, `bot-preamble.ts`). The bot has one ongoing
**Chat** session shared by the owner in Orca and by direct messages
(`bot-chat-session.ts`), running on the owner's installed agent CLIs (twenty
agents in `BOT_AGENTS`). `BotSchema.hostId` is a literal local host id for v1
(`bot-types.ts`: "v1 bots live on this computer; SSH and WSL hosts come later"),
`folder` is a slug rather than a path, and `permissionMode` is an optional
override. Slack/Linear/GitHub deliveries arrive through a hosted connector
service over a long-poll contract (`connector-poll-client.ts`,
`connector-hello.ts`); a bot has its own Slack app, while Linear and GitHub go
through Orca's shared apps, and people are admitted per service/workspace by
the owner.

**Security is owner-trust, not sandboxing.** A bot runs as its owner
(`bot-request-policy.ts`: "Whom the request is for travels with it as
information and never refuses it"), tool credentials are sealed on the host and
only relayed as a token plus relay address (`bot-tool-credentials.ts`), and
tool output is scrubbed for saved header values. The stated limit is explicit:
"a bot run that drops its token passes as the owner". Orca's broader stance is
that the worktree is the sandbox, with agents launched in full-autonomy modes.

**The orchestration graph is the serious part.** From
`docs/site/content/docs/cli/orchestration.mdx`: a **Run** is a durable
namespace and coordinator inbox that never schedules; a **Task** is a work item
with a spec, dependencies and status (`pending | ready | dispatched | completed
| failed | blocked`); a **Dispatch** is one attempt on a terminal and is the
lifecycle authority for `worker_done`; a **Message** is inbox mail (status,
dispatch, worker_done, escalation, question, heartbeat, …); a **decision gate**
blocks a task until the coordinator resolves it. A worker completion must name
**both taskId and dispatchId**, so a stale retry cannot complete the wrong
dispatch.

The SQLite schema enforces this: `dispatch_contexts` stores a launch-token
hash, capability hash, process incarnation, revocation time, depth and a
`consumer_generation` bumped whenever the dispatch is re-pointed at a pane or
process, fencing the prior consumer's mailbox deliveries. Dispatch authority is
re-read under `BEGIN IMMEDIATE` so it cannot race another state change
(`worker-dispatch-authority.ts`), and completion settles the dispatch and its
questions transactionally (`dispatch-completion.ts`). Mail has two lanes: whole
messages queued per turn for structured chat, and a PTY pointer lane for
terminals that never types the user's words into an agent. The coordinator loop
is `decomposing → dispatching → monitoring → merging → done` on a 2-second poll
with four concurrent workers by default, including stuck-DAG detection when
only blocked tasks remain.

**Worktrees are the unit of isolation.** Every task gets a real `git worktree`
with its own branch, shared gitignored paths, `.worktreeinclude` env copies,
nested child worktrees for orchestrated workers, and a Create → Work → Review →
Ship → Archive lifecycle. Review is worktree-scoped with annotate-AI-diff
comments that stay pinned across edits; commit/push/PR, stacked PRs and an
explicit force-push-with-lease live in the same panel.

**Chat and terminal are two views over the same agent.** Supported agents can
run as structured chat or raw CLI, a conversation can be copied between them
without killing the original, and session history/hibernation resume with the
agent's own flags and session id.

**Remote execution** covers SSH targets, a Remote Orca Server that owns
projects/worktrees/terminals/agents while clients are UI, cloud VM recipes, and
a mobile companion that is deliberately a remote control reached through a
relay, not a second IDE.

Orca's weaknesses: trust-based isolation, host-bound bots, an experimental
orchestration stack with a very large module count, and human-in-the-loop
stalls when a worker needs a permission decision.

### 2.4 Aleph

Aleph owns its loop in Rust. The core today:

- `agent/run_loop.rs` is a kernel-driven state machine (~12k lines) with
  `agent/kernel/` owning state, dispatch, transitions, continuation, ledger,
  signals, tools and profile.
- Durable projection exists beside it: `harness_runs` / `harness_turn_items`
  in `agent/runs.rs`, write-ahead turn claims (`agent/turn_claims.rs`),
  a restart-safe control-event outbox (`event_outbox.rs`), session
  task/step/inbox persistence and a drain queue (`sessions/`), and steering in
  `agent/mailbox/`.
- The planned replayable runtime (`agent/runtime/{model,store,coordinator,runner,step}.rs`
  with parts as the source of truth) does **not** exist yet; it is still
  `docs/AGENT_RUNTIME_PLAN.md`.
- Multi-agent work runs through `supervision.rs` (Task → Dispatch → Message →
  Gate), `swarm/` (sub-agent runner, DAG commands, batch scheduler), and the
  Crew layer (`agent/crew_rooms.rs`, `crew_team.rs`, `crew_memory.rs`,
  `world/crews.rs`).

So Aleph already has the durable projection and the multi-agent control plane,
but its run state still lives in a monolithic loop rather than in replayable
parts.

The verified capability matrix for Aleph today:

| Dimension | Verdict | Evidence |
|---|---|---|
| Durable turn runtime / runs / turn items | **Exists** (replayable runtime still a plan) | `agent/runs.rs`, `agent/turn_claims.rs`, `event_outbox.rs` |
| Provider model / own loop | **Exists** | `llm/` dialects, `crates/haru-host` SPI, no ACP module |
| Subagents / teams / crews / supervision | **Exists**, deepest area | `supervision.rs`, `swarm/`, `agent/crew_*.rs`, `world/crews.rs`, `agent_tools/code_mode_swarm.rs` |
| Approvals / permission modes / sandbox | **Partial** | `agent/permissions.rs`, `permission_store.rs`; no OS-level sandbox |
| Tools / MCP / deferred tools / result budgets | **Exists** | `router/`, `swarm/tools.rs` (12 KB inline cap, spill), `mcp/`, `tool_search` |
| Memory / compaction / checkpoints | **Exists** | `memory/`, `agent/compaction.rs`, `agent/checkpoints.rs` |
| Git worktrees / diff / review / PR | **Exists** | `agent/worktree.rs`, `harness_thread_diff`, `harness_review_checks`, `scm/` |
| Automation / routines / background jobs | **Exists** | `scheduled_tasks.rs` (cron, event, webhook, leader lease), EVO supervisor queue |
| Remote / multi-device / mobile | **Exists**, loopback-bound | `network/daemon.rs`, `network/remote.rs`, `network/aethlon_link.rs`, `apps/mobile` |
| Observability / usage / cost | **Exists but fragmented** | `telemetry.rs`, `cost/`, outbox, EVO reports, ledger |
| Testing / QA | **Exists and strong** | 3,410 Rust tests in the desktop crate, 478 frontend test files / 4,913 tests (measured green in this pass), `benchmarks/ark/`, `validator/` |

---

## 3. The multi-agent model, side by side

| Concern | Dusk | Synara | Orca | Aleph |
|---|---|---|---|---|
| Primary unit of work | `Assignment` in a tree (`work`/`consult`/`notify`) | Thread + Turn + provider Session, event-sourced | Run → Task → Dispatch | Supervision Task → Dispatch, Crew assignment/room, swarm item |
| Who executes | Engine driver: own API loop or wrapped CLI/ACP | Provider adapter over an external harness | Installed agent CLI in chat or PTY | Aleph's own ARK loop over model providers |
| Child agent | Child assignment | Provider-native child thread, Agent Gateway thread, or Hub worker | Dispatch worker in a nested worktree | Swarm sub-agent, `delegate_task`, Crew assignment |
| Team surface | Rooms, teams, Chief of Staff | Hub coordinator + Mates (SynMate + specialists) | Run coordinator + bots (SOUL/MEMORY home) | Crew rooms/teams/bots + crew goal trees |
| Fan-out limits | Depth 4, per-root request budget | Hub 3–8 workers, mates 8–12, delegation depth 3, 4/turn | 4 concurrent workers default | Rooms 2 default/8 cap, assignment depth 4, swarm 1–16 |
| Completion authority | Exactly-once report/wake invariants | Dispatch settle + recap; PR cards | taskId + dispatchId, launch-token commitment, consumer generation | Task/dispatch ids; subtree cancel; no launch-token/consumer-generation fencing found in `supervision.rs` |
| Durable agent state | SQLite assignment + append-only events | Event store + receipts + projections + delivery ledger | SQLite graph + fenced dispatch contexts | `harness_runs`/`harness_turn_items`, turn claims + operation journal, event outbox |
| Default access | Full access | Full access | Agent's own mode, often full-autonomy flags | Interactive review off by default; saved rules + path scope; Crew levels `ask/edits/auto/full/custom` |
| Sandbox | Bot box (bubblewrap/seccomp/egress/harness gate), strong on Linux/cloud | Provider's own sandbox modes (Codex read-only/workspace-write/danger-full) | Worktree treated as the sandbox; no sandbox layer | Path scope only; no OS-level sandbox |
| Memory | File-first + FTS5/embedding/entity/time fused by RRF + trust + journal | Hub `MEMORY.md` + quote-verified capture + global SynMate memory | `SOUL.md`/`MEMORY.md` in a bot home | L1/L2/L3 + Vanta; Crew memory has trust, journal, undo but lexical-only recall |
| Recovery | Restart reconciliation with outward-action detection | Receipts, `uncertain` delivery, runtime journal, startup reconciliation | Dispatch fencing, hibernation/resume | Turn claims + `uncertain` operations, outbox, abandoned-session settle |
| Git | Shadow checkpoints; no first-class worktree module | Managed worktrees, cleanup safety, disk graph, PR flow | Worktree-native, annotate diff, stacked PRs | Per-thread worktrees with merge/continue/abort, git-tree checkpoints, PR body/comments |
| Remote | Relay/pairing, phone app | Host = environment, relay, DPoP session credentials, E2E host secrets | SSH, Remote Server, cloud VMs, relay-backed mobile companion | Loopback daemon, Aethlon device link, SSH profiles, Expo mobile app |
| Observability | Per-turn usage ledger | Projection cursors, delivery states, provider journal | Dispatch mail, process incarnations | Telemetry, cost, EVO reports, ledger (separate stores) |
| Test culture | 1,721 server test files | Extensive targeted suites | Eval suites + ratchets | 3,410 Rust tests, 480 frontend test files, ARK benchmarks |

---

## 4. What Aleph does not have: the change list

Each item names the reference mechanism, what Aleph has today, the change to
make, and the evidence that would prove it. Priorities are about Aleph's own
risk and leverage, not about the reference products' importance.

### P0 — execution integrity and safety

#### P0-1. Make the run replayable from stored parts

- **Reference:** Synara's event-sourced core: a pure `decideCommand`, append-only
  events with per-stream versions, receipt-backed idempotency, projection
  cursors, and reactors that replay sequence gaps. Dusk's runtime contract adds
  the job-tree invariants.
- **Aleph today:** `harness_runs` / `harness_turn_items` are a durable
  projection beside the loop; turn claims, the operation journal and the event
  outbox are real. But `agent/run_loop.rs` still holds run state in locals, tool
  calls are not durable parts, and `agent/runtime/` does not exist.
- **Change:** finish `docs/AGENT_RUNTIME_PLAN.md`: `Session · Message · Part`
  with append-only parts and `seq` ordering, a tool call and result linked by
  `call_id`, transactional write-before-emit, a pure decision function for the
  next step, and a coordinator that admits exactly one execution per session.
  Keep the existing event names. Add command receipts keyed by a canonical
  intent fingerprint, and per-stream version fences.
- **Done when:** killing the app mid-run and restarting replays the same
  transcript and open tool parts; two simultaneous prompts start one runner;
  a cancel settles every open part; the UI renders only from parts.

#### P0-2. Fence dispatches and complete them by authority

- **Reference:** Orca's `dispatch_contexts`: launch-token hash, capability
  hash, process incarnation, capability revocation, depth, and a
  `consumer_generation` bumped whenever a dispatch is re-pointed, plus
  `worker_done` carrying both taskId and dispatchId. Dusk's exactly-once
  report/wake invariants.
- **Aleph today:** `supervision.rs` stores tasks, dispatches, messages and
  gates with ids, and Crew assignment cancellation walks the subtree; turn
  claims already fence workspace operations. There is no launch-token
  commitment or consumer-generation fence on a dispatch.
- **Change:** add a dispatch capability record (token hash, worker
  incarnation, generation, revocation) checked under the same transaction that
  accepts a completion; require both ids on every completion; assert one
  report and at most one wake per result as explicit invariants with tests.
- **Done when:** a stale or duplicated `worker_done` cannot complete a newer
  dispatch; a re-pointed dispatch fences the old consumer's mail; the
  invariants run in the test suite.

#### P0-3. Cascade cancellation with typed settlement

- **Reference:** Synara's per-thread teardown gate and turn cancellation
  (interrupted vs timed-out prompts require teardown); Dusk's cancellation
  cascades with typed outcomes; Orca's capability revocation.
- **Aleph today:** Crew assignment `cancel_subtree` cancels descendants and
  aborts their sessions, turn claims settle on exit paths, and the DAG
  cancellation gap has since been fixed: a shared `tokio::sync::watch` signal
  stops in-flight work at the next turn boundary and `poll_sub_agent` stops
  waiting (`docs/SWARM_AND_SUBAGENTS.md` "Fixed since this was written"). What
  is not yet a single contract is settlement: a cancelled child's open parts,
  room task and delegation row are not all closed with one typed outcome, and
  a tool call already executing is only stopped at its next boundary.
- **Change:** make the run tree the owner of every child (swarm item, DAG
  node, delegation, room task). A cancel walks the tree, signals each child,
  settles its open parts as interrupted, and records typed outcomes. Never
  mark a child completed because its parent was cancelled.
- **Done when:** a deterministic test cancels a DAG with running children and
  observes every child stopped and settled; no orphan process or row remains.

#### P0-4. Sandbox tool and shell processes at the OS boundary

- **Reference:** Dusk's bot box: process isolation plus an egress proxy/allowlist, a harness internal-route gate with a per-turn bearer, a credential broker, and seccomp. Synara's provider sandbox modes show why the mode must be per-turn and visible.
- **Aleph today:** `check_scope` path containment plus command-risk rules. There is no OS sandbox (no Seatbelt, bubblewrap, Landlock, AppContainer or Job Object usage in the Rust tree).
- **Change:** put a process-sandbox layer at the `HaruHost` boundary so the desktop and headless server share it: Windows restricted token/AppContainer plus Job Objects, macOS Seatbelt, Linux bubblewrap/Landlock plus seccomp; a per-turn egress proxy with an allowlist and resolved-IP checks; credential references instead of raw secrets in the child environment. Keep path scope as the inner check, not the only one.
- **Done when:** a shell child cannot write outside the workspace or reach a non-allowlisted address; tests cover each OS and an escape attempt returns a typed denial.

#### P0-5. Multi-root filesystem authority (other repos, any directory)

- **Reference:** Synara's project `additionalFolders` passed to the provider as
  `additionalDirectories` (Codex maps them to `writableRoots` under
  workspace-write, persisted per session and restored after restart). Dusk's
  per-turn `scope.readable`/`scope.readOnly` passed as `--add-dir`, with the
  bot-box plan keeping named folders writable only when the turn may write.
  Orca's `additionalDirectories`/`--add-dir` launch args.
- **Aleph today:** every check takes one `sandbox_root: &str`:
  `router/policy.rs::classify_command`, `agent_tools.rs::check_scope`,
  `db/chat.rs::check_sandbox_violations`, `fs_ops.rs::scoped` and the Crew
  guard. An absolute path outside that one root is blocked even for a read-only
  `dir`, `type` or `cd` (details in §9).
- **Change:** introduce a `WorkspaceScope` value object (primary root plus
  granted roots, each with `read | write | exec` access) and thread it through
  the router, file tools, shell classifier, fs ops and permissions. Grants are
  user-created, persisted, shown in the UI, inherited only by descendants, and
  audited. Add an explicit per-thread **Full filesystem** mode that is off by
  default, requires confirmation, is not inherited by spawned workers, and
  still enforces the safety floor (credential stores, system directories) and
  network policy. The OS sandbox from P0-4 allowlists the union of roots.
- **Done when:** `dir`/`cd` on a granted repository succeeds and a write there
  follows its grant level; a write outside every root is still refused; Full
  filesystem requires an explicit confirmation and cannot read the safety
  floor; every cross-root access is in the audit log.

#### P0-6. Named autonomy modes with safe defaults and explicit escalation

- **Reference:** Synara's Supervised / Auto / Full access mapped per provider capability; Dusk's ask/edits/auto/full/custom with a safety floor and engine caps.
- **Aleph today:** Crew members have `ask/edits/auto/full/custom`; the main harness gate has saved rules, a review toggle that is **off by default**, and a plan gate. There is no single named mode shown per thread.
- **Change:** expose one mode model across the main agent, Crew, subagents and delegated workers (Supervised, Auto-review, Full), map it to per-engine capability, show it on every thread, and require a confirmation to escalate. Keep the user's interactive autonomy, but give spawned workers a conservative default rather than inheriting blind autonomy.
- **Done when:** no escalation happens silently; a mode change during a turn is "next turn"; the gate enforces the saved mode in tests.

#### P0-7. Unify usage and delivery observability

- **Reference:** Dusk's per-turn usage ledger with trace fields; Synara's delivery states and projection cursors; Orca's dispatch mail.
- **Aleph today:** telemetry, cost, outbox, EVO reports and the ledger journal are separate stores; there is no one trace.
- **Change:** one append-only usage/trace ledger written per provider attempt and per tool, with `turnId`, parent id, outcome, steps, tools, provider, model, tokens, cost and delivery state. Propagate the trace id across subagents, delegations and rooms, and expose one query surface.
- **Done when:** a run tree's cost, steps and failures reconstruct from one table; a subagent's spend is attributed to its parent.

#### P0-8. Make a scheduled wake durable, admitted and bounded

- **Reference:** Dusk: an assignment is admitted before it runs, inbox delivery
  shares the dispatch transaction, restart distinguishes "did" from "might
  have done", and one report/one wake are invariants. Synara: command receipts,
  queued-turn promotions delivered with leases, and startup reconciliation.
  Orca: dispatch fencing around the worker that was actually launched.
- **Aleph today:** a 20 s ticker inside the Tauri app under a 90 s leader lease
  starts due tasks and only then advances `next_run_at_ms`
  (`mark_triggered_in_db`); overlap is a per-task `last_status` check; the
  4-run cap is process-wide; `timeout_ms` is stored but not enforced; there is
  no per-bot admission. Meanwhile `crates/haru-server/src/triggers/` implements
  a stricter engine (single-winner slot claim, HMAC webhook replay protection,
  bounded pending queue, in-flight tracking) and is now wired into the daemon's
  `main.rs`; the desktop ticker still uses the weaker semantics. Details in §8.
- **Change:** claim the slot with a compare-and-swap *before* starting
  (`UPDATE … WHERE id=? AND next_run_at_ms=?`), write a durable run row
  `starting → dispatched → settled` with an idempotency key, reconcile
  `starting` rows on boot, admit per bot/thread (one active turn, queue or
  skip), enforce the run deadline, and move the ticker into a service both the
  desktop and `haru-server` can run (the desktop becomes a subscriber/UI).
  Publish a wake log with the reason for every fire and skip.
- **Done when:** killing the app between start and mark cannot double-fire; two
  tasks for one bot serialize; a hung run settles by deadline; automations fire
  with the desktop closed while the server runs; and there is one wake engine,
  not a desktop scheduler and a server scheduler with different semantics.

### P1 — agent-team leverage

#### P1-1. Add a Hub coordinator layer over Crew rooms

- **Reference:** Synara's Hubs and Mates: a coordinator conversation with worker threads that share instructions, memory and a Library; server-owned monitoring (status lines, one summary per request, a 1-minute health scan, a stuck ladder, bounded auto-recovery); task identity keys with frozen plans; a recap that is idempotent.
- **Aleph today:** Crew rooms and teams are real (room tasks, verifications, events, shared experiences, assignments with depth/budget), and rooms auto-start delegation. There is no coordinator persona with shared instructions/memory/library, no server-side health ladder and no recap semantics.
- **Change:** extend the Crew room into a Hub: a coordinator thread, worker threads, shared instruction block, shared memory index and a Git-versioned Library. Add normalized `taskKey` + plan fingerprint, atomic slot claiming, and a server health sweep with a nudge → interrupt/resend once → "waiting on you" ladder. Deliver one summary per request and one recap per request (or per task) with the same message id on retry.
- **Done when:** a request that spawns three workers produces exactly one summary and no duplicate cards after restart; a hung worker is nudged and surfaced without model cooperation.

#### P1-2. Give agents one Agent Gateway contract

- **Reference:** Synara's thread-scoped internal MCP surface: `context`/`capabilities` first, exact batches (1–20), stable `requestId` and frozen plans, a wait tool driven by events, steer/interrupt, and authority ceilings (no driving a more privileged thread, no worktree proxy).
- **Aleph today:** `delegate`, `delegate_task`, `swarm_batch` and the Crew tools exist, but as separate tool surfaces with separate state. The gateway contract is not one discoverable surface.
- **Change:** define one internal MCP gateway over supervision/Crew with the same verb set. Persist operation records keyed by principal + turn + `requestId` + plan fingerprint; return the same ids on retry and refuse a changed plan. Enforce authority from the caller's runtime mode and worktree, and implement `wait_for_threads` on event subscriptions rather than polling.
- **Done when:** two concurrent requests for the last slot create exactly the right number; a retry returns the same ids; a lower-privilege caller cannot drive a higher-privilege worker.

#### P1-3. Project every child agent as a first-class thread

- **Reference:** Synara's `parent_thread_id` / `subagent_agent_id` / `subagent_nickname` / `subagent_role` projection, `SubagentRunCard`, `SubagentsDockPane`, composer strip, and per-child Message/Background/Stop.
- **Aleph today:** Swarm sub-agents run under the Orbit console and a session has a parent in the runtime plan, but there is no unified child-thread projection with folded launch cards and controls across swarm, delegation and Crew.
- **Change:** persist every child run with its parent and role, expose a grouped card per turn, keep cards after the parent finishes, and offer supported steer/background/stop. Keep provider-native and Aleph-created children distinguishable.
- **Done when:** a nested child appears under its launcher after the parent finishes and can be stopped or messaged from there.

#### P1-4. Merge proof, PR cards and server-checked watches

- **Reference:** Synara: PR card only after a finished worktree task, push only on a human press, merge card re-checks head/base/conflicts/BEHIND/BLOCKED, Merge proof reads the whole diff and flags removed tests/assertions/ignored failures, and a watch gate (`pr-checks`, `branch-head`, `url`) wakes the model only on change.
- **Aleph today:** Worktree diff/checks, PR body generation and PR review comments exist. There is no merge-proof gate and no watch-gate automation; PR actions live in the review/environment surfaces rather than as agent-issued cards that require a human press.
- **Change:** add a server-side `merge_proof` evaluator, chat cards for open-PR and merge with explicit human press, and watch gates on scheduled tasks with a baseline check, a daily wake cap and probe errors that never wake. The gate check must be server code, never a command written by the agent.
- **Done when:** an agent cannot merge; a stale PR card refuses with the reason; a watch with no change produces no model turn.

#### P1-5. Tighten context discipline

- **Reference:** Dusk: structured compaction with fixed headings and deterministic anchors for person messages/identifiers, 80% threshold, warm summary after a turn, idle compaction, delta replay for native sessions, cache-stable memory snapshot, 48 KB turn result budget with screenshot placeholders.
- **Aleph today:** `agent/context.rs` already compiles a budgeted snapshot with payload dedup and a version string, and `agent/compaction.rs` is substantial (75% threshold, reserve/keep-recent, chained-compaction guard, warm-cache prefix reuse). Tool results are capped at 12 KB with spill. Still missing per the code/docs: per-turn incremental cleanup before the threshold, content-addressed tool results, and delta replay when resuming a session. Anchor preservation for person corrections and exact identifiers is the piece worth checking against Dusk's deterministic anchors.
- **Change:** add delta replay for resumed sessions, per-turn incremental cleanup, and content-addressed tool results. Borrow Dusk's anchor list (every person message, standing corrections, exact identifiers, open plan steps) as explicitly non-paraphraseable compaction anchors if the current summary can drop them.
- **Done when:** a long session compacts without losing the last corrections or exact identifiers; a resumed session sends only unseen messages; a repeated large read costs a reference instead of a second copy.

#### P1-6. Upgrade Crew memory recall

- **Reference:** Dusk: FTS5 BM25 + local embeddings + entity + time, fused by reciprocal rank (`k=60`) with recency/trust adjustments, plus a journal and undo.
- **Aleph today:** Crew memory already has explicit trust (`verified` only for user/manual sources), instruction-like refusal, secret redaction, a journal and undo. Recall is lexical token overlap plus recency and confidence, capped at 20 facts.
- **Change:** add an FTS5 index and optional local embedding index over the same facts, entity and time windows, fuse with RRF, keep the trust penalty, and add supersedes/expiry so stale preferences stop winning. Keep the append-only journal.
- **Done when:** a fixture where the right fact shares no keywords with the query recalls correctly; a superseded fact no longer appears.

#### P1-7. Productize the Crew goal layer and swarm liveness

- **Reference:** Synara's goal-bearing threads and subagent UI; Dusk's tick-driven runtime; Orca's gate UI.
- **Aleph today:** the 12 crew goal tools are deferred and unclassified with no UI or telemetry (`docs/ALEPH_CREWS.md`), and a batch swarm only advances when the model calls `status`/`results`/`drain` (`docs/ALEPH_SWARMS.md`).
- **Change:** classify the crew tools (read-only vs write effects), add a goal-tree board on the Orbit console, and add a background pump/reactor that reconciles and refills swarm batches on supervision events instead of requiring a model call. Implementation boundary: `handle_code_mode_call` borrows the `call_tool` closure, so a pump that *starts* workers needs its own durable, authorized dispatch path (the P0-1 runtime); the reconcile half (settling finished items from supervision events) needs no new authority and can land first.
- **Done when:** a batch completes without the model polling; a blocked goal is visible with its dependency and lease holder.

#### P1-8. Adopt a host identity and remote credential model

- **Reference:** Synara: host Ed25519 keypair is the only host credential; clients get short-lived DPoP-bound session credentials; host secrets sync under an E2E sync key; relay grants are single-use and short-lived; the cloud is a directory and a pipe. Orca: relay-backed mobile companion.
- **Aleph today:** a loopback daemon with hashed pairing tokens, Aethlon Connect device linking, SSH profiles with encrypted credentials, and an Expo mobile app. The desktop bridge is still loopback-bound.
- **Change:** give each host a keypair identity, mint short-lived device-bound session credentials, sync host secrets end-to-end, and use single-use relay grants for remote clients. Keep loopback default and keep credentials out of the model.
- **Done when:** a leaked bearer without the device key is useless; rotation and revocation have tests; the phone reaches the host through the relay without the host exposing a port.

#### P1-9. Worktree lifecycle polish and review

- **Reference:** Synara: cleanup only when unused, clean, committed and old enough; 15 recent worktrees retained with 30-day snapshots; a disk graph; base-branch fetch with a 5 s timeout; setup actions. Orca: annotate-AI-diff comments pinned across edits, stacked PRs, explicit force-push-with-lease.
- **Aleph today:** per-thread worktrees with merge-back, continue-merge and abort-merge, git-tree checkpoints, review notes that are sent back as the next prompt, and PR comment publishing. What is not documented is automatic cleanup safety with retention, a disk-usage view, a base-ref fetch policy, stacked PR tracking or an explicit force-push-with-lease action.
- **Change:** add safe-delete checks (unused, clean, committed, old enough) with retention snapshots and a disk view, surface the base-ref fetch policy and timeout, and add stacked PR tracking plus an explicit force-push action. Keep the existing review-note loop.
- **Done when:** deleting a worktree with uncommitted work is refused; the disk view proves what was freed; a stacked PR's links all follow the thread.

#### P1-10. Bot identity, connectors and access requests

- **Reference:** Orca: a bot is homed in a folder with `SOUL.md`, `MEMORY.md` and `memory/`, has one ongoing Chat shared by the owner and DMs, receives Slack/Linear/GitHub deliveries through a signed connector contract, admits people per service/workspace, and relays sealed tool credentials.
- **Aleph today:** `BotProfile` has name, persona, kind, provider/model/fallbacks, per-thread overrides, memory notes, permission level and allowed/denied tools in the global DB. There is no bot home with identity files, no connector ingress to a bot chat, and no access-request flow.
- **Change:** give each bot a home directory with `SOUL.md`/`MEMORY.md`, one canonical chat thread, connector ingress that re-checks the bot on every delivery, host-answered access requests, and sealed credential relay for its tools.
- **Done when:** a Slack DM reaches the right bot and its reply lands in the same chat the owner sees; no secret enters the prompt; a denied person cannot start work.

#### P1-11. Gate and budget wakes, and give a bot a heartbeat

- **Reference:** Dusk's proactive routines run cheap deterministic checks
  before any model call and allow read-and-draft-only ticks. Synara's watch
  gates (`pr-checks`, `branch-head`, `url`) record a baseline, wake the model
  only on change, cap at 4 wakes/day and never wake on a probe error; its Hub
  health scan nudges and recovers stuck workers on the server. Orca's bot
  automations fire on events such as `github.ci_passed` or `github.pr_merged`.
- **Aleph today:** when a scheduled task is due it always starts a model run.
  There is no pre-model gate, no wake budget or coalescing, and no watch
  concept; a bot wakes only from a scheduled task, a room message or a person.
- **Change:** add a gate stage evaluated by server code before dispatch (file
  hash, branch head, PR checks, URL body hash, or an allowlisted predicate;
  never a command written by the agent), a per-task and per-bot daily wake
  budget with coalescing (at most one pending wake while a run is active), and
  a bot heartbeat that can carry a gate. Record the reason for every skip.
- **Done when:** an unchanged PR produces zero model turns; a gated watch
  records a baseline and wakes at most N times a day; the UI explains every
  skip and every wake.

### P2 — later, only after the above

- Voice calls/dictation, notch/ambient surfaces, richer widgets, phone PWA, delta app updates and a provider/plugin catalog.
- A production-scale EVO benchmark (the existing machinery has no demonstrated win; do not promote it on simulator evidence).
- Computer-use parity with Dusk's embedded browser/computer view and human takeover.

---

## 5. What Aleph already leads at (do not regress)

- **Owning the loop.** Aleph is the only one of the four that owns its agent loop and talks to model providers directly. That is the strategic differentiator; do not replace it with a harness-adapter layer.
- **Supervision already exists.** Task → Dispatch → Message → Gate is real, and `delegate` (sync) is kept distinct from `delegate_task` (supervised).
- **Crew depth.** Goal trees with dependencies, branch isolation, file leases, revision-aware test evidence, handoffs, shared validated experience and room verification are more than any single reference here has in one place.
- **Batch swarms.** A durable, idempotent 100-item scheduler with deterministic tests is ahead of Orca's and Dusk's ad-hoc fan-out.
- **Git-tree checkpoints.** Checkpoints are real pinned git trees with a throwaway index and a pre-restore safety checkpoint, not stash entries.
- **Automation breadth.** `scheduled_tasks.rs` has cron, event and webhook triggers, a leader lease, run history and a missed-run policy.
- **Test volume.** 3,410 Rust tests and 480 frontend test files is a serious base to refactor on.

---

## 6. What not to copy

- **Dusk:** its non-commercial license (no code copying), the 16k-line `server/index.ts`, Full access as the default, opt-out analytics, and subscription-CLI token reuse.
- **Synara:** god-services (an 11k-line `ProviderCommandReactor`), three concurrent sources of live truth, and putting core coordination behind a Pro entitlement plus a beta flag.
- **Orca:** treating the worktree as a security sandbox, launching agents with full-autonomy flags by default, and host-bound bots tied to a hosted connector service.
- **All three:** do not fork them, and do not import their harness-adapter layers. Aleph's loop is the product.

---

## 7. Evidence notes

- Synara was read from git objects at `HEAD` (`42b572494`, Synara 2.4.2) because its working tree is intentionally empty. Quotes are from `git show HEAD:<path>`.
- Dusk was read from `ref/dusk` at its checked-out revision; line references follow the file paths in §2.1.
- Orca was read from `refs/orca` (v1.4.214 per `package.json`); its bots docs are online-only, so bot behavior is reconstructed from code comments and types.
- Aleph claims were verified against source in `apps/desktop/src-tauri/src`, `crates/`, `apps/desktop/src` and `apps/mobile`; where a doc is the only evidence it is named as a doc.

---

## 8. Wake-up and scheduling audit

This section answers the question directly: *if I give a bot a task to do at
regular events, how does the agent get woken up, and what logic needs to
change?*

### 8.1 The exact wake path in Aleph today

```text
scheduled_tasks::init                       (scheduled_tasks.rs:2712)
  tokio interval, every 20 s                 (SCHEDULER_POLL_SECS, :32)
  leader gate on automation_leader_lease    (90 s TTL, :37-40)
    -> expiry sweep                         (settle_expired_tasks_in_conn)
    -> SELECT due tasks                     (enabled, next_run_at_ms <= now,
                                             trigger_kind in interval/every/
                                             daily/at/cron, :2765-2773)
    -> skip if last_status running|queued   (:2785)
    -> missed-run policy skip|catch_up      (:2792, 5 min late threshold)
    -> global start limiter (4)             (MAX_CONCURRENT_AUTOMATION_RUNS, :36)
    -> spawn trigger_task_with_overrides   (:2817-2824)
         -> trigger_bot_task               (:2234)
              room_id?  -> room_send_message      (:2246)
              otherwise -> run_bot_by_name_or_id (:2273)
                   bot thread = bot.thread_id or new (:2604-2607)
                   persist thread before start (:2668)
                   new session id, crew task row, tool policy,
                   memory continuity, audit  (:2673-2710)
                   start_session_for_bot returns at start (:2741)
         -> or harness_start_task          (:2442)
              thread id sched:<task>:<now>, optional worktree (:2378)
         -> mark_triggered_in_db           (advances next_run, :2289)
         -> publish scheduled.task.triggered (:2297)
... the run happens asynchronously ...
-> record_session_outcome                 (:2548)
     matches last_session_id, writes last_status only (:2556-2567)
```

Other wake sources use the same fire path:

- **`on_chat`** fires from `harness.rs:1355` when a person's chat starts and the
  prompt matches the task's pattern; a cap-blocked fire is recorded `skipped`
  (`scheduled_tasks.rs:2495-2545`).
- **`event`** is a Tauri command (`scheduled_tasks_fire_event`, :2892) matching
  an event name pattern; **`webhook`** is the daemon route with a
  constant-time token compare (:2956, :2648).
- **`manual`/run now** calls the same trigger with overrides.

There is also a second, stricter scheduler in the headless server:
`crates/haru-server/src/triggers/` (definition, service, store, http, security,
template). It has durable trigger definitions (`webhook | schedule | manual`),
a persisted **single-winner claim per due slot** before firing
(`TriggerStore::claim_due`), **durable webhook replay protection** recorded
before the fire (`record_delivery`), a bounded persisted **pending queue** with
`skip`/`queue` concurrency, in-flight task ids, fire records, cron schedules and
bounded prompt templating. It used to be inert (its module docs said so until
`main.rs` declared it). This change declares `mod triggers`, spawns its
scheduler at daemon startup and mounts its HTTP router beside the REST surface
(`cargo check -p haru-server` passes). The desktop `scheduled_tasks.rs` ticker
is still a separate wake path with weaker slot semantics, so the two
schedulers still need to be unified on one contract.

### 8.2 What is already solid

- Real cron parsing with timezone and DST-aware next-run computation
  (`parse_cron_expr`, `next_cron_after_in_tz`, `compute_next_run_at_ms_ext`).
- A single leader across app instances via a durable lease, so two windows
  cannot double-fire.
- Missed-run policy (`skip`/`catch_up`), a 5-minute late classification, an
  expiry sweep, a per-task run history (1,000 rows), dry-run mode and a hard
  concurrency cap.
- Bot-aware routing: a task can target a Crew bot (with its own provider/model,
  memory, tool policy and audit row) or a room, or the generic harness agent.
- The bot's thread is persisted before the run starts, so the conversation
  survives a crash.
- Event and webhook ingress with payload bounds (8 KiB) and constant-time
  token comparison.

### 8.3 Part-by-part audit: what logic needs to change

| Part | Logic today | Failure it allows | Change |
|---|---|---|---|
| Ticker (`init`, :2712) | 20 s poll inside the Tauri process | No automations while the desktop is closed | Move the ticker into a shared service crate both hosts run; the desktop UI subscribes. Keep one leader lease across both |
| Server trigger engine (`crates/haru-server/src/triggers/`) | Complete engine with claim-before-fire, replay log, pending queue and in-flight ids; now wired into `main.rs` (scheduler + HTTP router) | Two schedulers with different semantics; the desktop path still lacks claim-before-fire | Port the trigger semantics into the desktop scheduler (or make the desktop a client of the server engine), then delete the duplicate |
| Slot claim (:2289, :2450) | Start the run, then advance `next_run_at_ms` | Crash between start and mark fires the same slot again after restart | Compare-and-swap the slot first (`WHERE next_run_at_ms = ?`), write a `starting` run row, start, then mark `dispatched`; reconcile `starting` on boot |
| Overlap guard (:2785) | Per-task `last_status` string | Two different tasks can run the same bot/thread at once; a stale status can block a task | Per-bot/thread admission with one active turn and an explicit queue/skip policy; reconcile orphan rows (bots.rs already reconciles some) |
| Concurrency cap (:2813) | Process-wide start limiter of 4, held only until the session starts | It bounds starts, not active runs; no fairness per bot | Rename the semantic, hold capacity against the run row, add per-bot fairness and a queue |
| Timeout (`timeout_ms`) | Stored and validated, never enforced ("out of scope here") | A hung run holds the thread forever | Thread a deadline into the turn and settle `failed/timeout`; surface it in the run row |
| Bot fire (:2234) | Starts a new session on the bot thread with no admission | Concurrent wakes on one thread; no steer/queue semantics; no idempotency key | Route the wake as a durable inbox message through the mailbox/supervision path with an idempotency key |
| Room fire (:2246) | `room_send_message` is a different wake shape | Scheduled work and room work have different records and limits | Give both the same run identity and settlement |
| Outcome (:2548) | Updates `last_status` by session id | No per-run outcome, error class, duration, cost, retry or escalation | Write a run outcome row, then apply a retry/backoff/notify policy |
| Gates | None: every due task starts a model run | Wasted model turns when nothing changed | Add a server-checked gate stage (see P1-11) |
| Wake budget/coalescing | None | A frequently due task can burn tokens; overlapping wakes pile up | Per-task and per-bot daily budget, one pending wake, recorded skip reason |
| UI | List/toggle/history | A person cannot see why a task did or did not run | Show next run, gate state, wake count, last outcome and a wake log |

### 8.4 How the references wake agents

| System | Wake mechanism | What it adds over Aleph |
|---|---|---|
| **Dusk** | One `tick()` loop dispatches due assignments; a settlement writes the requester's inbox item in the same transaction and the requester resumes on the next tick. Routines add cron/timezone/DST, missed-run policy, overlap prevention and 12 h catch-up; proactive routines run deterministic pre-checks so a quiet tick costs no model call; background jobs notify a bot with outside-tainted data and can never start jobs | Transactional wake delivery, exactly-once report/wake invariants, pre-model checks, explicit missed-run receipts |
| **Synara** | Hub scan loop (1 s active / 30 s idle) claims capacity and starts workers; `MateReactor` sweeps delegations every 10 s, memory every 30 s, idle every 120 s; automation scheduler + watch gates; Hub health scan every minute; queued turns promoted under leases; inbox delivered with the dispatch | Server-owned monitoring and recovery, watch gates with baseline/4-a-day/no-wake-on-error, durable queued turns |
| **Orca** | Coordinator loop polls every 2 s, workers mail the coordinator, decision gates block a task; bots are woken by connector deliveries (Slack/Linear/GitHub long-poll) into one ongoing chat; automations fire on events such as `github.ci_passed` | Event-driven bot wakes and a mail-based coordinator, with dispatch fencing |

### 8.5 Target wake flow for Aleph

```text
trigger (schedule | event | webhook | on_chat | watch gate)
  -> gate: server-code predicate over repo/PR/URL state   (cheap, no model)
  -> claim: CAS the slot + insert run row (idempotency key) (durable)
  -> admit: per-bot/thread admission, budget, coalescing    (bounded)
  -> dispatch: mailbox message or supervised task           (fenced)
  -> observe: session/turn parts, deadline, cancellation    (replayable)
  -> settle: outcome row, next slot, retry/backoff policy   (exactly once)
  -> notify: coordinator/person recap, wake log             (idempotent)
```

The key shift is that a wake becomes a **durable, idempotent, admitted
message** rather than a direct function call from a timer. That single change
makes gates, budgets, restart reconciliation, per-bot serialization and
observability fall out naturally, and it is what Dusk, Synara and Orca each do
in their own vocabulary.

### 8.6 Implementation status in this pass

| Item | State | Evidence |
|---|---|---|
| Headless trigger engine wired into the daemon | **Done** | `mod triggers;` + `spawn_scheduler` + `http_router` merge in `crates/haru-server/src/main.rs`; `cargo check -p haru-server` → `EXIT=0` |
| Server-checked wake gates | **Done** | `TriggerGate` (`branch-head`/`file-hash`/`pr-checks`), `decide_gate`, `probe_gate`, `evaluate_gate`, tick hook in `crates/haru-server/src/triggers/`; `cargo test -p haru-server triggers::` → **33 passed, 0 failed** |
| Desktop durable start claim + per-bot admission | **Code done, tests blocked** | `try_claim_due_in_conn`, `reconcile_stale_start_claims_in_conn` in `scheduled_tasks.rs`; `cargo check -p haru` → `CARGO_EXIT=0`; the haru test profile cannot build while another cargo process holds its build artifacts (tauri-build, os error 32) |
| Desktop `timeout_ms` enforcement | **Done** | Durable `timeout_at_ms` set at fire, re-anchored on queued promotion, cleared on settle; the scheduler sweep settles `timeout` and aborts the session. `cargo check -p haru` → `CARGO_EXIT=0`; unit test added |
| Shared gate decision | **Done** | `crates/haru-runtime/src/wake_gate.rs` (`GateDecision`, `decide_gate`, `utc_day_key`); `cargo test -p haru-runtime wake_gate` → 2/2 passed; `haru-server` triggers now import it and still pass 33/33 |
| Hub coordinator core | **Done (pure + store + shared context), room admission/settlement/sweep pending** | `agent/hub.rs`: task-key normalization, plan fingerprints, replay/conflict admission, hub-vs-global capacity, health ladder, settlement with grace, idempotent recap ids/text, bounded shared context; `agent/hub_store.rs`: SQLite context/task/recap tables, capacity claim, stale-start recovery, single-winner recap, `hub_context_get/set` commands; `crew_rooms::dispatch_room_batch` composes the shared context into every worker prompt. `cargo test -p haru --lib agent::hub` → **18/18 passed** (health sweep + room task mirror/settlement helpers included); `cargo check -p haru` → `CARGO_EXIT=0` |
| Merge proof | **Done** | `agent/merge_proof.rs` (7/7 tests); gated `scm_merge_pull_request` and the `github` merge op (agent merges cannot force), `scm_merge_proof` for the UI, and the UI shows the proof before its confirmed merge (tsc/ESLint/SCM tests green) |
| Desktop wake gate (`scheduled_tasks.rs`) | **Done** | `watch_*` columns, `agent/wake_gate.rs` (7/7 tests), bounded `branch-head`/`file-hash`/`pr-checks` probes, `scheduled_task_set_gate`, quiet-slot advance and tick hook; `scheduled_tasks` tests 30 passed + the one fixed test passed; the Schedules UI has the gate editor (tsc/ESLint/tasks tests green) |
| One shared scheduler for desktop + server | **Not done** | The desktop ticker and the server `triggers/` engine still have different semantics |
| Multi-root workspace authority | **Done** | `haru-host` scope 11/11 tests; `cargo check -p haru` green; frontend build green |
| Frontend regression suite | **Done** | `npm run test` → 478 files / 4,913 tests passed, `EXIT=0`; `tsc` and ESLint clean; `npm run build` green |

---

## 9. Directory authority: why a command to another repo was blocked

> Implementation note: P0-5 is implemented in this change. `WorkspaceScope` lives in
> `crates/haru-host/src/scope.rs` (11/11 unit tests green); the grant registry and Tauri
> commands are in `apps/desktop/src-tauri/src/agent/workspace_roots.rs`; enforcement is wired
> into `agent_tools::check_scope_access`, `router::classify_command`, `fs_ops` and the host
> write path; the UI is Settings → Agent → Workspace Folders. P0-8's durable start claim is in
> `scheduled_tasks.rs` (`try_claim_due_in_conn`,
> `reconcile_stale_start_claims_in_conn`, per-bot admission). `cargo check -p haru` passes
> (`CARGO_EXIT=0`).

### 9.1 The exact failure

In the reported run, a Crew worker was asked to improve the Aleph source at
`C:\Users\jenit\Desktop\BuildPublic\Nori-monorepo\HARU`. It ran:

```text
dir "C:\Users\jenit\Desktop\BuildPublic\Nori-monorepo\HARU"
```

and got:

```text
Tool error: Blocked: paths outside the project root are blocked for Pilot
(token 'C:\Users\jenit\De...')
```

That message comes from `router/policy.rs::classify_command` (lines
1213-1253):

1. `command_path_tokens` lexes the command, strips quotes and keeps words
   that look like paths (drive letter, leading `/`, `~`, `./`, `../`).
2. Every absolute token is normalized against `sandbox_root` and tested with
   `escapes_root`.
3. If it escapes, the result is `RiskLevel::Blocked`, with a reason chosen by
   verb ("recursive delete", "writes", or the generic "paths outside the
   project root").

Two details matter:

- The check is **verb-independent** and runs before the blocked/elevated/
  confirm needles and before `NAV_COMMANDS`. So even `dir`, `type` or `cd` into
  another repository is blocked. (`db/chat.rs::check_sandbox_violations`
  exempts `cd`/`pushd`/`pwd`; the router classifier does not - the two checks
  disagree.)
- The token is outside because the session's single `sandbox_root` is the bot
  folder, project, or worktree - not `C:\...\HARU`. A worktree thread's main
  checkout is outside by construction; a Crew bot has its own `dir`; a swarm
  child inherits the caller's root.

"Pilot" is the mode name in the message, not a separate sandbox.

### 9.2 Five checks, one root each

| Check | What it guards | Behavior |
|---|---|---|
| `router/policy.rs::classify_command` | shell path tokens | Blocks any absolute token outside the root, whatever the verb |
| `agent_tools.rs::check_scope` | file tool paths (`view_file`, `write_to_file`, patches, list dir) | Canonicalized component compare against one root |
| `db/chat.rs::check_sandbox_violations` | legacy shell scan | `cd` exempt; blocks redirect writes, network tools, `ssh`, registry writes and outside paths |
| `fs_ops.rs::scoped` | frontend file operations | Same single-root `check_scope` |
| `agent/bots.rs::crew_guard` | Crew tool policy | Path scope, egress and the Crew safety floor |

Every one takes `sandbox_root: &str`. That type is the root cause: the system
can express "inside the project" but not "inside the project or these other
folders I granted".

### 9.3 Why not just delete the check

There is no OS-level sandbox yet (P0-4), so this classifier is the only
filesystem containment on the tool path. Deleting it would make every absolute
path reachable and leave only the static blocked needles. The right fix is to
widen the authority **explicitly** and keep a floor, not to remove the check.

### 9.4 How the references do it

- **Synara** treats extra folders as project data: `project.additionalFolders`
  is passed to the provider session as `additionalDirectories`
  (`ProviderCommandReactor.ts:2782-2811`). Codex maps them to `writableRoots`
  under its workspace-write sandbox (`codexAppServerManager.ts:879-884`), the
  set is persisted per session and restored after restart, and the docs are
  explicit about the limits: worktree mode isolates only the primary folder,
  Git/checkpoints cover only the primary folder, and providers that cannot take
  extra folders refuse the chat instead of silently working without them.
- **Dusk** passes per-turn `scope.readable`/`scope.readOnly` folders to Claude
  as `--add-dir` (`server/drivers/claude.ts:1144`), supports
  `permissions.additionalDirectories` in bot settings, and its bot-box plan
  keeps a named folder writable only when the turn may write it
  (`server/bot-box/plan.test.ts:144`). Approval level and path scope are
  separate layers.
- **Orca** forwards `additionalDirectories`/`--add-dir` through its agent
  launch args (Claude, Codex, ACP) and exposes `--extra-agent-args`
  (`src/main/claude/structured/launch/*`, `src/main/codex/structured/launch/*`).
  Its worktree is the practical boundary, but a shell agent can still reach the
  host unless the OS isolates it.

### 9.5 Design: a workspace scope, not a single root

Replace `sandbox_root: &str` with a value object:

```rust
struct WorkspaceScope {
    primary: PathBuf,                 // project or thread worktree
    grants: Vec<RootGrant>,           // user-created, persisted
}
struct RootGrant {
    path: PathBuf,
    access: Access,                   // Read | Write | Exec (Write implies Read)
    scope: GrantScope,                // Thread | Project | Bot
    origin: GrantOrigin,              // User | ProjectConfig
}
```

Rules:

1. **Grants are explicit and user-created.** Add folders from the thread/project
   UI ("Folders this thread can access"), pick `read`, `write` or `exec`, and
   see them in the transcript header. Nothing is granted implicitly.
2. **Enforcement is one function.** `WorkspaceScope::check(path, need)` is used
   by the router, `agent_tools`, `fs_ops`, `db/chat`, permissions and the Crew
   guard. A path is allowed if it is under any root with sufficient access.
   Symlinks resolve first and the resolved path is checked.
3. **Command semantics.** `cd <grant>` is allowed with `exec` (or `read` for a
   pure listing); read commands need `read`; redirections and mutating verbs
   need `write`; a token under no root stays blocked with the same message,
   now naming the attempted root.
4. **Inheritance is downward only.** A thread grant applies to its children;
   a child cannot grant upward or to a sibling. A spawned worker does not get
   `Full filesystem` just because its parent had it, unless the grant says so.
5. **Full filesystem is a mode, not a default.** Per thread, explicit,
   confirmed, audited. It makes the root set the whole filesystem (or all
   drives) but does **not** disable the safety floor (credential stores,
   system directories, destructive OS operations - `BLOCKED_NEEDLES`) or
   network policy.
6. **The OS sandbox allowlists the union.** When P0-4 lands, the process
   sandbox's writable/readable roots are the same `WorkspaceScope`; network
   remains a separate allowlist. A sandbox and a path check that disagree are
   a bug.
7. **Remote hosts get their own roots.** A remote SSH profile carries its own
   scope; a local path grant means nothing there.
8. **Audit.** Every cross-root decision (allow or deny) records session, root,
   command/tool, and grant id in a bounded local table.

### 9.6 Concrete implementation order

1. Add `WorkspaceScope` in `crates/haru-host` (shared by desktop and server)
   with unit tests for overlap, `..`, symlinks, case-insensitivity and
   drive-relative Windows paths.
2. Thread it through `router/policy.rs` (`classify_command` takes the scope),
   then `agent_tools.rs`, `fs_ops.rs`, `db/chat.rs` and `permissions.rs`.
3. Add persistence + Tauri commands + the UI list, defaulting to the current
   single root so behavior does not change until a grant is added.
4. Add the per-thread Full filesystem mode behind a confirmation.
5. Feed the same scope to the OS sandbox from P0-4 when it lands.

The immediate answer to the reported block is therefore: grant
`C:\...\HARU` to that worker's thread (read, or write if it should edit), or
run it in the main checkout instead of a worktree. Until grants exist, the
workable workaround is to point the session's project at the repository the
command needs, or use a relative path inside the current root.

