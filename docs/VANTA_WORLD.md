# Vanta world: how agents use it

Status: the world is wired end to end for agent visibility, task ownership and
advisory claims. Read this before adding a world feature or teaching an agent a
new world tool.

The engine lives in `crates/vanta-world`; the host seam is
`apps/desktop/src-tauri/src/vanta/`. The engine is deliberately **an observer, not a manager**:
it records what happened and answers questions. The harness owns lifecycle.

## 1. What the world holds

| Fact | Type | Owner |
|---|---|---|
| Agents present, their role, lifecycle and last-seen time | `vanta_world::Agent` | `RunGuard` in `vanta/agentlink.rs` |
| Units of work: id, summary, assignee, state | `vanta_world::Task` | `RunGuard::track_task` |
| Advisory file/symbol reservations with a TTL | `vanta_world::Claim` | `vanta::claim` on each write target |
| Scoped rules (policy observations) | `vanta_world::Rule` | the service layer |
| A bounded event log | `vanta_world::EventLog` | every mutation above |
| The index revision and dependency epochs | `VantaWorld` | `VantaService` after each commit |

The world does **not** hold notes, embeddings or memory. Those belong to
`apps/desktop/src-tauri/src/memory/` and are exposed as `save_memory_item` / `memory_search` /
`memory_graph` / `memory_overview`. The world is small, bounded and rebuilt from
the run itself; memory is large, searchable and user-curated. Mixing them would
make every claim pay the memory subsystem's cost and make memory's retention
policy depend on a bounded event log.

## 2. Lifecycle: `RunGuard`

`RunGuard` is the one place an agent is registered and settled. It is created in
`agent/run_loop.rs` for a session and in `swarm/runner.rs` for a sub-agent.

- `RunGuard::begin` registers the agent and sets its first lifecycle.
- `track_task(summary)` creates one world task, assigns it to the agent, and
  moves it to `running`. The first call wins; later calls return the same id.
- `set(lifecycle)` moves a live run; `finish(lifecycle)` settles it.
- `apply` releases claims first, then moves the agent, then settles the task:
  `Done → done`, `Failed → failed`, `Cancelled → cancelled`. A non-terminal move
  leaves the task running, because only a terminal lifecycle says the work ended.
- `Drop` cancels an unsettled run, so a panic or early `?` cannot leave an agent
  `Running` or a task open forever.

A session tracks the user prompt; a sub-agent tracks its goal. That is the row a
sibling sees on the board, and it survives the run in `vanta_tasks`.

## 3. What an agent can read

Three surfaces, intentionally different:

1. **Per-turn awareness** (`world::world_awareness_for_agent`) — a bounded
   paragraph injected into the prompt. It says which siblings are active, what
   they hold, and the live world line. It is re-read every turn, so a sibling
   that starts later appears without restarting the session.
2. **`world_board`** — the full markdown board on demand: agents, tasks, file
   claims, contested files, recent activity. Bounded by
   `agentlink::BOARD_MAX_*`; a busy project cannot push a page into every turn.
3. **`vanta({ op: "world" })`** — the same world as structured JSON
   (`WorldView`): `agents`, `tasks`, `claims`, `conflicts`, `rules`, `index`,
   `event_histogram`, `recent_events`, `stages`. Use this when the model needs
   to filter or count rather than read prose.

The inspector's **World** tab renders the same task list for a person:
running first, then pending, then finished (newest first), with the assignee and
a running/open/total count.

`world_status` is the harness view (sessions and DAGs), not the Vanta view; it
also carries the Vanta awareness line. Both are read-only.

## 4. What an agent cannot do

- Start, stop, pause, schedule or cancel another agent. The harness owns
  lifecycle. `world_status` and `world_board` say this explicitly.
- Enforce a claim. The world claim is advisory and visible; the exclusive,
  path-prefixed, TTL'd refusal is `router::claims`. A write that the router
  refuses is a real refusal; a world conflict is a fact to report.
- Write notes into the world. Use `save_memory_item` for durable knowledge and
  `memory_search` to read it back.

## 5. Persistence

The nine `vanta_*` tables in `vanta/schema.rs` are the engine-declared durable
half, and the same module also creates the knowledge tables
(`vanta_memories`, `vanta_memory_links`, `vanta_notes`):

- `vanta_agents`, `vanta_tasks`, `vanta_claims`, `vanta_rules`, `vanta_events`
  are saved by `VantaService::save_world` at shutdown / project close.
- `vanta_bootstrap` calls `load_world`; tasks restore under their stored ids.
- Claims are TTL'd. A crash loses only the run's unpersisted claims, which
  expire anyway; a task restored from a previous process that has no live agent
  is visible as history, not as a lock.

The index half (`vanta_files`, `vanta_symbols`, `vanta_edges`, …) is a separate
`vanta.db` sidecar and is not part of the world tables.

## 6. Where to add a feature

- **A new fact about a run** → add it to `RunGuard` and settle it in `apply`, or
  add a service method that logs a `WorldEvent`. Do not add a second registry.
- **A new read for agents** → add it to the board renderer and `WorldView` (so
  the UI and `vanta op world` agree), then to the `vanta` schema/prompt.
- **A new write an agent may make** → it is not a world write. Put it in the
  appropriate subsystem (memory, planflow, git) and log a world event only if
  siblings need to see it. Agents must not gain lifecycle powers.
- **A new claim source** → route it through `vanta::claim` and
  `router::claims`; do not invent a third reservation store.

## 7. Memory and notes: ported first slice

HARU now ports the core of upstream Vanta's code-aware knowledge layer. It is
deliberately **not** part of `vanta-world`; it has its own tables and tools:

- `vanta_memory` (`apps/desktop/src-tauri/src/vanta/memory.rs`) — durable memories with
  `session | repo | user | workspace` scopes, provenance, confidence, revision,
  file/symbol links, lexical recall and soft retraction. The body is sealed with
  the project content key, so recall decrypts candidates and ranks them in Rust
  instead of using an FTS index over plaintext.
- `vanta_note` (`apps/desktop/src-tauri/src/vanta/notes.rs`) — commit-able notes attached to a
  file (optionally a symbol), exported to `.vanta/notes/*.md` with frontmatter.
  Staleness is the source file's current hash vs the recorded one, and an
  existing edited export is never overwritten: the incoming version lands under
  `.vanta/notes/conflicts/`. `vanta_notes_sync` imports person edits back into
  the database; a stale export is copied to `conflicts/` and the database is
  left alone.

The Vanta inspector's **Knowledge** tab lists memories and notes, shows stale
badges and links, and runs the note sync import.

What the first slice does not yet do, compared with upstream:

- memories have no branch/commit fields, expiry, supersedes chain or FTS5;
- notes are stale by source-file hash, not by each symbol's fingerprint;
- the Knowledge tab lists active memories and notes; it does not edit them
  (agents use the tools) and has no cross-project view.
- `workspace` is the current project. Cross-project shared memory remains the
  separate `shared_memories` path.

When extending, keep the boundary in this document:

1. Notes and memories are **not** world facts. They get their own tables and
   their own tools; the world only observes that a run produced one if siblings
   need to know.
2. The tool surface is explicit and bounded: `vanta_memory`
   (`remember`/`recall`/`forget`/`tree`) and `vanta_note`
   (`write`/`list`/`read`/`retract`). `save_memory_item` remains the simple
   key/value path.
3. Port the upstream invariants: no silent promotion, multiple symbol links
   kept, revision change marks stale instead of deleting, note conflicts are
   written rather than overwritten.

