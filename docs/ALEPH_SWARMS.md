# Aleph batch swarms (Code Mode API + Rust scheduler)

Aleph's batch swarm scheduler fans one request out to many supervised workers
without opening a second delegation path. A **batch** is a keyed, ordered list
of worker items. Every item is dispatched through the existing supervised
`delegate_task` flow (`supervision::delegate_from_tool`), so each item:

- passes the same host permission gate as a direct `delegate_task` call
  (`authorize_code_mode_inner` → saved rules, sandbox scope, review approval);
- runs in the caller's active session (`active_tool_session()`), inheriting its
  project, worktree, provider and model;
- lands on the same supervision board (`supervision_tasks` /
  `supervision_dispatches`) that the Supervisor UI already shows.

The scheduler itself lives in
`apps/desktop/src-tauri/src/agent_tools/code_mode_swarm.rs`. It is wired into
Code Mode through `code_mode.rs` (host-side interception in the protocol drive
loop), `code_mode_protocol.rs` (catalog + alias) and `code_mode_runner.js`
(`haru.swarm` helper). `supervision.rs` is not modified.

## Code Mode surface

Inside a `code_mode` script, call `haru.swarm(...)`:

```js
const batch = await haru.swarm({
  op: 'submit',
  key: 'lint-fix-2026-12-17',
  concurrency: 4,
  max_retries: 1,
  items: [
    { id: 'api', title: 'Fix API lints', task: 'Fix clippy findings in crates/api', kind: 'edit' },
    { id: 'ui',  title: 'Fix UI lints',  task: 'Fix eslint findings in apps/desktop', kind: 'edit' },
    // ... up to 100 items
  ],
});

// Wait in-call until the batch is terminal (or the bounded timeout expires).
// The host keeps reconciling finished workers and dispatching queued items
// while it waits, so the script never polls and needs no timers.
const drained = await haru.swarm({ op: 'drain', key: 'lint-fix-2026-12-17', timeout_ms: 120000 });
if (drained.timed_out) {
  // Resumable: the durable batch keeps its state; call drain/status again later.
  console.log(JSON.stringify({ status: drained.status, counts: drained.counts }));
} else {
  console.log(JSON.stringify({ status: drained.status, counts: drained.counts }));
}
```

Sugar methods are equivalent to the object form:

```js
await haru.swarm.submit({ key, items, concurrency, max_retries });
await haru.swarm.status(key);                 // or (key, { ... })
await haru.swarm.results(key);
await haru.swarm.retry(key);                  // retry every failed item
await haru.swarm.retry(key, { item: 'api' }); // retry one failed item
await haru.swarm.cancel(key);                 // cancel the whole batch
await haru.swarm.cancel(key, { item: 'ui' }); // cancel one item
await haru.swarm.drain(key, { timeout_ms: 120000 }); // wait in-call for terminal state
await haru.swarm.list({ limit: 20 });
```

The same API is available through the canonical tool name:

```js
await haru.tool('swarm_batch', { op: 'status', key });
await haru.swarm_batch({ op: 'status', key }); // catalog proxy
```

`op` may be omitted when `items` is present (shorthand for `submit`).
`swarm_batch` is not a router tool: `drive` in `code_mode.rs` intercepts it in
the host process before the callback, so it is validated as `invalid_call`
before any state is touched and never reaches `run_tool` as an unknown name.

## Operations

### `submit`

```json
{
  "op": "submit",
  "key": "unique-batch-key",
  "concurrency": 4,
  "max_retries": 0,
  "items": [
    {
      "id": "optional-item-id",
      "title": "optional worker title",
      "task": "required worker goal",
      "context": "optional extra context",
      "kind": "edit"
    }
  ]
}
```

- `key` (required): idempotency key, unique per project directory.
- `items` (required, 1–100 entries): each item needs a non-empty `task`;
  `kind` defaults to `edit` and must be one of `research`, `edit`, `verify`,
  `pr`, `bug` (the enum the supervised `delegate_task` schema accepts) **or an
  explicitly marked micro/pure kind** (see below).
- `id` defaults to `#1`, `#2`, …; ids must be unique within the batch.
- `concurrency`: 0 or omitted → 4; clamped to 1–16.
- `max_retries`: automatic retries for failed workers; clamped to 0–5.

On submit the scheduler creates the batch (or replays the existing one), then
reconciles and dispatches the first wave of up to `concurrency` items.

Response is a **status snapshot** (see below) with `idempotent_replay`:

```json
{
  "batch_id": "swarm-8f3a1c0d5e6b7a90",
  "key": "lint-fix-2026-12-17",
  "project_dir": "/path/to/project",
  "thread_id": "thread-…",
  "status": "running",
  "idempotent_replay": false,
  "cancelled": false,
  "concurrency": 4,
  "max_retries": 1,
  "created_at_ms": 1766000000000,
  "updated_at_ms": 1766000000000,
  "counts": { "total": 25, "queued": 21, "running": 4, "done": 0, "failed": 0, "cancelled": 0 },
  "items": [
    {
      "index": 0,
      "id": "item-0",
      "title": "Task 0",
      "kind": "edit",
      "state": "running",
      "attempts": 1,
      "task_id": "task-…",
      "dispatch_id": "dispatch-…",
      "sub_agent_id": "sub-agent-…",
      "updated_at_ms": 1766000000000
    }
  ]
}
```

### Explicit micro/pure workers

`kind` may opt a single item into the harness micro profile, but only
explicitly: an unmarked kind (`research`, `edit`, `verify`, …) always keeps the
full profile.

- `micro` / `pure` — prompt-only worker: no tools, no memory, no repo
  context. Use it for batches of small pure-reasoning items (classification,
  extraction, short answers).
- marked read-only kinds such as `research:micro`, `read:pure`, `micro-read`,
  `pure-plan` or `micro:research` — the worker keeps a read/research base but
  its tool schemas are restricted to the pure read-only allowlist
  (`view_file`, `grep_search`, `lsp_*`, `memory_search`, `git_status`, …), with
  read-only kernel permissions and a capped turn/timeout budget.

A marker is mandatory and only the read/plan/research bases can be marked:
`read` alone, `edit:micro`, `verify:micro`, `pr:pure`, `bug:micro` and
`micro:edit` are all refused. Editing, verification, PR/bug review and
unmarked kinds are unchanged. The scheduler forwards the exact kind to
`delegate_task`; the supervised runner resolves the profile and schema
restrictions, so a batch item can never get a micro profile the caller did
not ask for.

### `status`

`{ "op": "status", "key": "…" }`

Reconciles every running item against the supervision board, applies automatic
retries, and dispatches queued items while `running < concurrency`. Returns the
status snapshot (without worker result payloads).

Because workers run in the background, a call is what advances the batch:
`status`/`results` settle finished workers and start the next queued items up
to the concurrency bound, and `drain` does the same while waiting until the
batch is terminal. A batch that is never called again keeps its durable state
and the supervision board keeps the workers' own records.

### `results`

`{ "op": "results", "key": "…" }`

Same reconciliation and pump as `status`, but each item also carries its exact
result fields:

```json
{
  "index": 3,
  "id": "item-3",
  "state": "failed",
  "attempts": 1,
  "task_id": "task-…",
  "dispatch_id": "dispatch-…",
  "sub_agent_id": "sub-agent-…",
  "summary": null,
  "error": "worker 3 failed",
  "changed_files": []
}
```

For a completed worker: `state: "done"`, `summary` = dispatch summary,
`error: null`, `changed_files` = dispatch changed files.

### `retry`

`{ "op": "retry", "key": "…", "item": "optional-item-id" }`

Settles the batch first, then moves failed items back to `queued` and pumps
again. With `item`, only that item is retried (error if it is not failed); with
no `item`, every failed item is retried. A cancelled batch refuses retries —
submit a new batch key for remaining work. The response is a status snapshot
plus `"retried": <count>`.

### `cancel`

`{ "op": "cancel", "key": "…", "item": "optional-item-id" }`

- Whole batch: sets `cancelled`, marks every `queued` item `cancelled`
  (`error: "cancelled before dispatch"`), signals every `running` worker via
  `swarm::runner::cancel_sub_agent` and marks it `cancelled`
  (`error: "cancelled while running"`). Already `done`/`failed` items keep
  their results. Later `status` calls never dispatch more work.
- One item: same for that item only; the rest of the batch continues.
  Cancelling an already-cancelled item is an idempotent no-op. Cancelling a
  running item frees its concurrency slot, and the same call refills it from
  the queue.

The response is a status snapshot plus `"cancelled_items": <count>`.

### `list`

`{ "op": "list", "limit": 20 }` (limit clamped to 1–50)

Returns `{ "batches": [{ "batch_id", "key", "thread_id", "status", "cancelled",
"concurrency", "max_retries", "counts", "created_at_ms", "updated_at_ms" }] }`
for the current project directory **and calling thread**, newest first.

### `drain`

`{ "op": "drain", "key": "…", "timeout_ms": 120000 }`

Reconcile, pump and wait inside the same authorized Code Mode call until the
batch is terminal (no `queued` and no `running` items) or the bounded timeout
expires. While waiting it:

- wakes on supervision worker events (`supervision.*`, `swarm.*` on the event
  bus) and reconciles immediately, with a short bounded fallback wait when no
  event arrives;
- refills every freed concurrency slot from the queue and dispatches the next
  items through the same host callback (`delegate_task`), so no script-side
  polling, `setTimeout` or extra model turn is needed;
- applies the same automatic retry rules as `status` on every reconcile.

`timeout_ms` defaults to 30000 and is clamped to 100–300000, then bounded by
what is left of the script deadline (minus a 2 s return margin), so `drain`
always returns before the script timeout. The response is a results snapshot
plus `"timed_out"`, `"resumable"` and `"elapsed_ms"`: on timeout the batch is
left exactly as the board has it, and a later `drain`/`status` continues from
there.

## Driving a batch

Every `swarm_batch` call advances the batch as far as it can: `pump` keeps
dispatching until every queued item is either running (up to `concurrency`) or
the queue is empty, and a dispatch-start failure does not hold a slot, so the
same call moves on to the next item. `drain` extends that over time by waiting
inside the call for worker events (bounded fallback), reconciling and refilling
until the batch is terminal or its timeout expires.

Nothing else advances a batch: workers keep running in the background, but a
batch that is neither drained nor polled keeps its durable state until the next
call. The dispatch callback is scoped to the Code Mode call, so no background
pump can start new workers after it returns. If a script times out before the
batch is terminal, its durable state is untouched and the next call resumes
exactly where the board left it.

## Durability, scoping and idempotency

Batches and items are stored in the user-global Aleph database in two tables
owned by this module (created on first use):

- `aleph_swarm_batches (id, project_dir, thread_id, batch_key, spec_hash,
  concurrency, max_retries, cancelled, created_at_ms, updated_at_ms,
  UNIQUE(project_dir, thread_id, batch_key))`
- `aleph_swarm_items (batch_id, idx, item_key, title, task, context, kind,
  state, attempts, task_id, dispatch_id, sub_agent_id, summary, error,
  changed_files_json, updated_at_ms, PRIMARY KEY (batch_id, idx))`

A batch belongs to one `(project_dir, thread_id)` scope. `thread_id` is the
conversation thread of the calling Code Mode session (resolved through the
harness run lineage; the session id when lineage is unknown, `local` outside a
harness session). Every lookup is scoped by both: a key that belongs to another
thread of the same project is rejected with an explicit "belongs to a different
thread" error, and `list` only returns the caller's thread.

Identity is deterministic, not random:

- `batch_id = "swarm-" + fnv1a64(project_dir + "\0" + thread_id + "\0" + key)`
- `spec_hash = fnv1a64` over every item's `id`, `title`, `task`, `context` and
  `kind` (length-prefixed so field boundaries are unambiguous).

Submitting the same key with the same item definition again from the same
project and thread returns the existing batch
(`"idempotent_replay": true`), reconciles it, and never creates
duplicate items or duplicate dispatches. Scheduling knobs (`concurrency`,
`max_retries`) may be updated on an identical replay. Re-using a key with a
different item definition is refused with an error.

Durability across restarts: `supervision::reconcile_stale` marks interrupted
dispatches `failed` ("interrupted by app restart") when the app starts; the next
`status`/`results` call settles those items from the board as `failed`. If the
process stopped after the attempt marker was persisted but before the
supervision task id was recorded, reconciliation reports the item `failed` with
`"dispatch was interrupted before the supervised task was created"` instead of
silently re-running it. If a task id is not visible in the supervision board
window (the board returns the 200 most recently updated tasks), the item stays
`running` — the scheduler never fabricates a result.

## Concurrency and reconciliation

- **Bounded resource concurrency.** At most `concurrency` items of a batch are
  `running` at once. `pump` only dispatches a queued item when a slot is free;
  dispatch-start failures do not occupy a slot, so the pump moves on to the
  next queued item. `concurrency` defaults to 4 and is clamped to 16.
- **Exact reconciliation.** `reconcile_item` matches each running item to its
  own supervision task/dispatch by stored ids:
  - dispatch `completed` → item `done`, `summary`/`changed_files` copied;
  - dispatch `failed` → item `failed`, `error` = dispatch error (or
    `"worker failed"`), `changed_files` copied;
  - dispatch `running`/`paused` (decision gate) → item stays `running`;
  - no dispatch yet, task `done`/`failed` → settled accordingly.
- **Automatic retry.** When `max_retries > 0`, a failed item that actually got
  dispatched (`dispatch_id` present) and has `attempts <= max_retries` is
  requeued on the next reconcile. Dispatch-start failures (permission denial,
  spawn error — no `dispatch_id`) are never retried automatically; use an
  explicit `retry` after fixing the cause.
- **Attempt markers.** Each attempt increments `attempts` and persists the item
  as `running` *before* the dispatch call, then persists the returned ids after.

## Batch status values

| status | meaning |
|---|---|
| `queued` | no item running, at least one queued |
| `running` | at least one item running |
| `cancelled` | batch cancelled (or every item cancelled) with nothing active |
| `failed` | nothing active, not cancelled, at least one failed item |
| `partial` | nothing active, some items done and some item-cancelled |
| `completed` | every item done |

## Rust API

`agent_tools::code_mode` re-exports the scheduler surface:

- `execute_swarm_op(store, host, scope, request, dispatch)` — the whole
  scheduler as one async function. `scope: SwarmScope { project_dir,
  thread_id, deadline }` scopes batch lookups and bounds `drain`; generic over
  `SwarmStore` (durable storage),
  `SwarmHost` (supervision board + cancel signal) and a `dispatch` closure that
  performs one supervised delegation and returns `DispatchOutcome { task_id,
  dispatch_id, sub_agent_id }`.
- `parse_swarm_request(value)` — validates `swarm_batch` arguments into
  `SwarmRequest`; shared with the Code Mode protocol resolver.
- `handle_swarm_call(project_dir, args, call_tool, deadline)` — the Code Mode
  entry point: resolves the registered app handle
  (`permission_store::app_handle()`), resolves the calling thread through the
  harness lineage, builds `SqliteSwarmStore` + `SupervisionHost`, and dispatches
  each item by invoking `call_tool("delegate_task", { title, task, context,
  kind })`.
- `SqliteSwarmStore` / `MemorySwarmStore` — production SQLite store and
  in-memory test store, both implementing `SwarmStore`.
- `SupervisionHost` — production `SwarmHost`: `board()` calls the public
  `supervision_board(app, None)` command; `cancel()` calls
  `swarm::runner::cancel_sub_agent`.
- Types: `SwarmBatch`, `SwarmItem`, `SwarmItemSpec`, `ItemState`, `SwarmOp`,
  `SwarmRequest`, `SwarmScope`, `DispatchOutcome`, `SwarmBoardView`.
- `is_allowed_kind(kind)` — true for a base delegate kind or an explicit
  micro/pure kind (the same check the parser applies).
- Constants: `SWARM_TOOL = "swarm_batch"`, `MAX_BATCH_ITEMS = 100`,
  `DEFAULT_CONCURRENCY = 4`, `MAX_CONCURRENCY = 16`, `MAX_RETRIES = 5`,
  `DEFAULT_DRAIN_MS = 30000`, `MAX_DRAIN_MS = 300000`, `ALLOWED_KINDS` (the base
  delegate kinds).

Permission and session flow for a Code Mode call:

1. Script calls `haru.swarm({...})`; the runner sends one RPC call to Rust.
2. `resolve_call` maps it to canonical `swarm_batch` and validates it
   (`invalid_call` on bad input, before any state changes).
3. `drive` intercepts `swarm_batch` and calls `handle_swarm_call` in the host
   process.
4. For each item dispatched, `handle_swarm_call` invokes the host callback with
   `("delegate_task", {title, task, context, kind})`. The callback runs the
   same `authorize_code_mode_inner` gate and router dispatch as a direct call,
   then `supervision::delegate_from_tool` creates the task and spawns the
   worker in the active session.
5. `status`/`results`/`retry`/`cancel`/`drain` reconcile through
   `supervision_board`, cancel through `cancel_sub_agent`, and `drain` also
   waits on `event_bus` supervision events (bounded fallback) while keeping the
   callback in scope to dispatch the next items.

## Limits

- Up to **100 items per batch** (more than 20 is a normal case; 25, 50 and 100
  are covered by deterministic tests).
- `concurrency` 1–16 (default 4), `max_retries` 0–5.
- `kind` is one of `research`, `edit`, `verify`, `pr`, `bug`, or an explicitly
  marked micro/pure kind (`micro`, `pure`, `research:micro`, `read:pure`, …).
- `drain` timeout 100–300000 ms (default 30000), further bounded by the script
  deadline; it returns a resumable snapshot when it expires.
- `list` returns at most 50 batches, newest first.
- Batch state is namespaced by the Code Mode working directory
  (`project_dir`), the calling thread (`thread_id`) and the key; another
  thread cannot read or drive the batch.

## Deterministic tests

`code_mode_swarm.rs` carries deterministic scheduler tests that exercise the
real reconcile/pump/retry/cancel code with `MemorySwarmStore`, a fake
`SwarmHost` and a scripted dispatcher (no LLM, no Node; only the drain tests do
short bounded waits):

- `batch_of_5_reconciles_exactly_with_bounded_concurrency` — 5 items,
  concurrency 3.
- `batch_of_25_runs_past_twenty_items_and_reconciles_exactly` — 25 items
  (> 20), concurrency 5, mixed deterministic failures, then retry to completion.
- `batch_of_50_reconciles_exactly_with_automatic_retry` — 50 items,
  concurrency 7, `max_retries: 1` auto-retries exactly the failed items.
- `batch_of_100_reconciles_exactly_with_bounded_concurrency` — 100 items,
  concurrency 9, exact per-item results and counts.
- Plus idempotent submit/conflict, cancel (batch + item), dispatch-start
  failure, restart reconciliation, `list`, request validation,
  explicit micro/pure kind parsing and dispatch, one-poll
  reconcile/refill, thread scoping (cross-thread rejection), and drain
  (whole-batch completion in one call, resumable timeout, deadline bound)
  tests.

Each size test asserts: initial wave equals `min(total, concurrency)`; observed
simultaneous workers never exceed `concurrency`; every item ends in the exact
state/summary/error/changed-files/attempts scripted for it; counts sum to the
batch size; and the total number of dispatches matches expectations (including
retries).
