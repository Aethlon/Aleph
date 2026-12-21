# ARK - Adaptive Rust Kernel

**Status:** architecture locked, v1.0 (decision record). ARK is the target architecture for
HARU's agent runtime. This document records the locked decisions and the mapping to the
current implementation; the user's full v1.0 specification remains the authority.

**North star:** one kernel, many agents, one execution authority, dynamic capabilities.

ARK is a local-first, adaptive, durable, actor-based execution kernel in Rust. The five
logical planes are **control** (sessions, scheduling, mailboxes), **intelligence**
(instructions, skills, context, Vanta, memory), **execution** (inference, tools, Code Mode,
permissions), **durability** (history, checkpoints, storage, recovery) and **presentation**
(IDE, ADE, CLI, remote). These are responsibility boundaries, not five OS processes.

## Locked decisions

| # | Area | Decision |
|---:|---|---|
| 01 | Project intelligence | `.haru` + `AGENTS.md`, hybrid enforcement |
| 02 | System instructions | adaptive incremental instruction revisions |
| 03 | Skills | global installation, cross-harness discovery, hybrid activation |
| 04 | Execution loop | one unified adaptive durable Rust kernel |
| 05 | Sessions/storage | durable inbox, intelligent persistence, typed runtime history |
| 06 | Code Mode | Psychoscript Rust strategy, durable mailboxes, leases and fencing |
| 07 | Orchestration | dynamic task graphs and scoped ARK instances |
| 08 | Context/memory | local-first memory, adaptive retrieval, compaction and learning |
| 09 | Code quality | Vanta-aware Quality Gate and incremental verification |
| 10 | Recovery | incremental checkpoints, operation reconciliation, safe resumption |

## Execution model

- One loop implementation with many isolated run instances: primary, child and delegated
  runs differ in capabilities, context scope, permissions and budget - not in execution
  semantics.
- Each agent is a logical actor with its own mailbox; the scheduler wakes only agents with
  executable work. Suspended agents release their worker lease but keep logical ownership
  of the thread, so a follow-up cannot start a second primary run.
- Execution states: queued, running, suspended, recovering, verifying, completed,
  cancelling, aborted, failed, exhausted. Hibernation is a resource condition, not a
  terminal outcome.
- The kernel sketch is `process signals -> boundary -> resolve action -> dispatch ->
  commit -> settlement`. `engine.rs` must stay an orchestrator, never another 6,000-line
  feature dump.

## Durable state

- Durable journal plus incremental snapshots and content-addressed blobs.
- Canonical records are stored once and projected into views; chat history survives
  compaction.
- Lifecycle transitions, mailbox admission, operation records and their journal events
  share one transactional boundary.
- Operation intents are persisted so interrupted effects can be reconciled.

## Typed runtime events

Namespaces: `ark.*`, `core.*`, `skill.*`, `codemode.*`, `tool.*`, `agent.*`, `mailbox.*`,
`context.*`, `vanta.*`, `memory.*`, `quality.*`, `checkpoint.*`, `gateway.*`, `recovery.*`.
Existing runtime events should be normalized into these, not duplicated.

## Crate ownership (target)

`haru-protocol` (IDs, commands, events, DTOs), `haru-runtime` (composition/lifecycle),
`haru-agent` (ARK kernel), `haru-session` (threads/history/inbox), `haru-orchestrator`
(scheduling/leases), `haru-gateway` (models), `haru-tools` (registry/Code Mode),
`haru-host` (authorized native execution), `haru-storage`, `haru-memory`, `haru-quality`,
`haru-config`, `haru-telemetry`, `haru-lsp`, `haru-terminal`, `haru-remote`,
`haru-vanta`. Existing crates should be extended where their responsibility already
matches; ARK must not depend on the desktop app, Tauri, frontend state or concrete
providers. The runtime injects capability implementations.

## Invariants (current -> target)

| Concern | Current | Target |
|---|---|---|
| Execution kernel | 4 implementations | 1 implementation |
| Conversation history | multiple builders | 1 authority |
| Run liveness | competing signals | 1 lifecycle |
| Permissions | overlapping gates | 1 host boundary |
| Tool execution | independent paths | 1 executor |
| Agents | separate loops | ARK instances |
| Context | repeated payloads | adaptive projections |
| Storage | unexplained 12 GB | measured and governed |
| Instructions | static/fragmented | versioned/dynamic |
| Skills | harness-specific | global compatibility |
| Code quality | prompt-dependent | enforced contracts |
| Recovery | fragmented | durable reconciliation |

## Roadmap (phases)

0. Baseline/runtime audit: inventory the four loops, audit DB and payloads, fix Windows test
   runner, investigate AppHang, capture latency/success benchmarks.
1. Canonical contracts and sessions: shared IDs/commands/typed events, one Rust session
   authority, one conversation history, unified Send/Steer/Queue/Stop, one frontend
   subscription model.
2. Extract the unified ARK kernel: transitions from the main loop, sub-agents through ARK,
   sync delegation as child instances, retire the TS execution path, preserve
   cancellation/recovery.
3. Durable storage and recovery: mailboxes, claims/leases/fencing, operation intents,
   payload deduplication, versioned snapshots/hibernation.
4. Tools and Psychoscript: unify native/MCP registration, consolidate host permissions,
   pin the Psychoscript runtime, unify direct/composed execution, Code Mode continuation.
5. Adaptive intelligence: `.haru` rules, global skills, instruction revisions, Vanta
   context, local memory, adaptive compaction.
6. Intelligent orchestration: scoped child profiles, dynamic task graphs, conflicting
   writes, mailbox child results, parallel cost benchmarks.
7. Quality and architectural enforcement: baseline-aware Quality Gate, validators,
   boundaries/design tokens, Vanta affected-test selection.
8. Runtime UI and production hardening: render ARK/Core events, expandable traces,
   storage dashboard, signed upgrade tests, full regression/crash/clean-machine tests.

## Metrics

Task success, first-action latency, end-to-end latency, inference/token/tool/context/cost
efficiency, storage growth, hibernation RAM released, recovery reliability, maintainability.

## Open blockers

Database size cause, Psychoscript Rust maturity, Rust dependency cycles, Windows backend
test runner, runtime ownership when the desktop closes, checkpoint compatibility,
performance baselines, AppHang.

## Mapping to the current tree (2026-12-07)

- The main loop is `apps/desktop/src-tauri/src/agent/run_loop.rs`; `harness.rs` owns sessions. Sub-agents
  are `swarm/runner.rs`; synchronous delegation is in `swarm/tools.rs`; a legacy TypeScript
  orchestrator remains in `apps/desktop/src/lib/agent/subagent/orchestrator.ts`.
- The loop audit found one shared main loop for IDE and ADE, four total loops, abort being
  recorded as failure (fixed in source), zombie sessions (fixed in source), a double
  permission gate, dead plan-first gate, queue/resume races and claim-store loss (fixed in
  source). Permission consolidation and kernel unification remain.
- Frontend packages already staged: `apps/desktop/src/packages/{ui,motion,workbench,agent-ui,
  markdown,settings,commands}`. The target crate/package layout is in `ARCHITECTURE.md`.

## Headless and CLI front-ends (status)

The presentation plane includes three non-GUI front-ends today, all of which
are bridges rather than embeddings. Full status, commands and deployment
notes: [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md).

- **Desktop daemon** (`apps/desktop/src-tauri/src/network/daemon.rs`):
  the full harness exposed at `/api/v1/*` on loopback with pairing tokens.
  This is the backend the `haru` CLI drives by default
  (`crates/haru-cli/src/client.rs`), including thread continuity and the
  approval/question gates. See [`REMOTE_MODE.md`](REMOTE_MODE.md).
- **`haru-server`** (`crates/haru-server`): standalone daemon (`serve`),
  one-shot runner (`run`) and external-queue poller (`runner`). It runs its
  own limited loop (`agent.rs`/`tools.rs`) behind the `crates/haru-host`
  boundary (`LocalHost`), never the desktop session DB; its store is
  server-local (`HARU_DATA_DIR`/`HARU_OUT_DIR`). The CLI reaches it as a
  configured remote, as a spawned loopback subprocess fallback
  (`Remote::spawn_local`), or as the `--standalone`/`--once` one-shot child
  process. `TauriHost` (`apps/desktop/src-tauri/src/host.rs`) implements the
  same boundary for the desktop, but only the checkpoint, file read/write/run
  and `vanta` context arms route through it so far.
- **Target (planned, no code yet):** `haru`/`haru cli` embedding the kernel
  in-process against the desktop project DB once phases 2–4 above land
  (`haru-agent`/`haru-host`/`haru-storage` extraction), and a
  `haru headless` long-lived daemon with declared agents, providers,
  webhook/cron/manual triggers, work dirs and budgets behind the
  authenticated API. Today there is no `haru cli`/`haru headless` subcommand,
  no wired declared-agent config, and no trigger routes in the
  `haru-server` router — work starts only on authenticated requests or via
  the external origin queue. Do not document either as available.
