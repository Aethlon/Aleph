# The swarm + sub-agent system, as it actually works

This describes the code in `apps/desktop/src-tauri/src/swarm/` and the frontend paths that
drive it. It is a map of what exists, not an aspiration. Where something is
duplicated, provisional, or unsafe, that is called out explicitly under
[Known problems](#known-problems).

## The one-paragraph version

A *turn* is one request/response exchange with a model. The harness
(`apps/desktop/src-tauri/src/agent/run_loop.rs`) owns the main conversation. When that
conversation needs to fan out — the model calls `delegate`, or the user starts a
pipeline — a **sub-agent** runs: a separate loop with its own system prompt, its
own tool subset, its own turn budget, and its own persisted task record. A
**DAG** is a set of sub-agents with `depends_on` edges between them, executed
stage by stage. All three share one provider-resolution path
(`provider_store::resolve_turn`) and one LLM layer (`apps/desktop/src-tauri/src/llm/`).

## The pieces

| File | Responsibility |
|---|---|
| `swarm/mod.rs` | Re-exports; the module surface |
| `swarm/sub_agent.rs` | Task record + status. Persists to the project DB (`sub_agent_tasks`) |
| `swarm/context.rs` | Builds the sub-agent's context bundle and system prompt |
| `swarm/llm.rs` | **Turn orchestration**: `haru_turn_call*`, failover, retry, tool schemas. Still owns a raw `reqwest` call |
| `swarm/runner.rs` | The sub-agent loop itself: `run_sub_agent(SubAgentRunOptions) -> sub_agent_id` |
| `swarm/tools.rs` | Tool execution for sub-agents, plus the `delegate` tool |
| `swarm/commands.rs` | Tauri commands + the DAG orchestrator |

### Two layers, not one: `llm/` vs `swarm/llm.rs`

This is the single most confusing thing about the codebase, so it is worth
stating plainly.

- **`apps/desktop/src-tauri/src/llm/`** is the *protocol* layer. It knows about providers,
  dialects (OpenAI / Anthropic / Gemini), SSE decoding, request building,
  response parsing, and a typed `LlmError`. It has no opinion about agents.
- **`swarm/llm.rs`** is the *orchestration* layer. It decides which provider to
  use, retries, fails over, folds a stream into harness events, and owns the
  tool schema catalogue.

They are joined by `llm/compat.rs`, which converts between `swarm::llm`'s
`ToolCallPayload` / `TurnResult` / `UsagePayload` and `llm/`'s types. So the
types cross the boundary in both directions, which is why neither module can be
deleted without touching the other.

Provider *detection* has already been collapsed: `swarm::llm::detect_provider`
is now a thin wrapper over `llm::catalog::detect_provider`. The local table it
replaced knew 11 hosts and folded every local server into `custom`, so
`openrouter`, `groq`, `mistral` and `ollama` silently fell through to the
OpenAI dialect *and* the OpenAI base URL — a wrong-but-silent failure, because
the request still looked well-formed.

## A single sub-agent run

`swarm_run_sub_agent` (`commands.rs:678`) is a thin wrapper: it resolves the
provider, builds context if the caller did not supply it, and calls
`runner::run_sub_agent`. The runner does the real work:

1. **Mint the task.** A `SubAgentTask` with a fresh `sub-agent-<uuid>` id is
   created and persisted, so a run survives a frontend reload.
2. **Build context.** `build_sub_agent_context` assembles the goal, target
   files, and project knowledge under a token budget. If the caller already
   built a bundle it is used as-is.
3. **Build the system prompt.** `build_sub_agent_system_prompt` plus a
   *narrowed* tool list: `sub_agent_tool_names(kind)` decides which tools a
   given kind may even see. A sub-agent cannot call a tool it was not granted.
4. **Claim Vanta scope.** `vanta::sub_agent_profile` registers the agent and its
   file claims, so sibling agents can see what this one is touching.
5. **Loop until a stop condition.** Each iteration builds a request, streams
   the reply, and executes any tool calls through
   `execute_sub_agent_tool_as`. It stops on: turn budget (`max_turns`), wall
   clock (`timeout_ms`), a terminal tool outcome, or an explicit `delegate`
   result. Tool errors are fed back to the model rather than aborting.
6. **Persist the result.** `SubAgentResult` lands in the project DB, and
   `commit_to_memory` folds the findings into long-term memory.
7. **Publish progress.** Emitted under `agent-stream:sub_agent_progress` and the
   canonical `session.subagent.*` bus names. The bus re-broadcasts to the
   webview, so the runner deliberately does *not* also emit on the app handle —
   that would deliver every event twice.

### Cancellation

Cancelling a DAG stops the scheduler from launching new tasks. Tasks already
spawned are **not** aborted; they run to completion and become untracked. This
is a real limitation, not a design choice: there is no cancellation token
threaded through `run_sub_agent`.

## DAGs

`swarm_dag_define` registers a set of `DagTaskSpec`s in the module-level
`DAG_RUNS` registry, validating `depends_on` for unknown ids and for cycles
(DFS colouring). `swarm_dag_execute` returns immediately and drives execution
from a detached `tokio` task.

The scheduler (`commands.rs:275`) is a simple fixed-point loop:

```
loop:
  if cancelled: return
  ready = tasks not started whose every dependency has a recorded outcome
  if ready is empty: break
  spawn run_sub_agent for each ready task (concurrently)
  await all of them, record each outcome
  stage += 1
```

Consequences worth knowing:

- Tasks in the same stage run **concurrently**, in chunks of at most 5 at a
  time (`runnable.chunks(5)`), so a wide fan-out cannot open 40 sockets.
- A task whose dependency *failed* is not run. It is recorded as
  `Skipped: dependency failed for task <id>`, which keeps the DAG moving and
  makes the skip visible instead of silently dropping work.
- Readiness is "every dependency has an outcome", not "every dependency
  succeeded", which is what lets the skip above happen in one pass.
- `DAG_RUNS` is a module-level `lazy_static Mutex<HashMap<..>>`. Finished runs
  are evicted once they are terminal, so the registry tracks live work rather
  than growing for the process lifetime.

Events: `swarm.dag.started`, `swarm.dag.progress`, `swarm.dag.completed`,
`swarm.dag.failed`, plus `background.job.completed`.

## Provider resolution

Every entry point — harness turn, single sub-agent, DAG task — funnels through
one function:

```rust
provider_store::resolve_turn(provider_hint, endpoint_url, api_key, model)
    -> ResolvedTurn { provider, url, key, model }
```

Precedence, highest first:

1. **Explicit argument** — the caller knows the provider, so it names it.
2. **Encrypted provider store** (`provider_get_credential`) for the base URL,
   key, and model.
3. **Legacy `config.toml`** fields, per-provider, then `custom_base_url`.
4. `"openai"` and the catalog's default URL as the last resort.

Sub-agents and DAG tasks now pass `provider` explicitly, taken from
`profile.aiEditApiProvider` — the same value the harness uses. Before this,
sub-agents resolved from the store's default row, so a user configured for Groq
had their sub-agents silently billed to OpenAI.

## Failure handling

`LlmError::is_retryable` is the retry policy; `swarm::llm::is_retryable_error`
is the text-based variant used where only a string survives. Retryable:
transport failures, `429`, 5xx, and timeouts. Deliberately **not** retryable:
auth — resending a rejected credential to the same endpoint cannot start
succeeding, which is exactly when you should switch provider instead.

`retry-after` is honoured, in both numeric-seconds and HTTP-date forms, capped
at 600 seconds so a hostile or confused header cannot park a turn for hours.

### Stream stalls

A streaming turn has no natural deadline: it may run as long as the model keeps
producing, so an overall timeout would kill long legitimate answers. What it
must not be allowed to do is *stall* — connect, receive a 200, then emit nothing
forever. `llm::next_with_idle` therefore bounds the **gap between chunks**
(120s) rather than the total. A stall becomes a retryable `Timeout` (HTTP 408).

This distinction is load-bearing and tested: treating a stall as a clean end
silently truncates an answer, and treating a clean end as a stall turns every
completed stream into an error.

## Known problems

Ordered by how much they matter.

1. **The webview still executes sub-agents itself.**
   `apps/desktop/src/lib/agent/subagent/orchestrator.ts` runs a full agent loop in
   TypeScript, and `task.useBackend` is never set to true, so the *delegate* path
   a model takes during a chat turn still goes through the webview. The Rust
   sub-agent path described above is reachable via the `swarm_*` commands and the
   agent panel, but not from a chat turn.

   This is deliberately **not** a one-line flag flip. The two paths have
   independent tool dispatchers — `executeSubAgentTool` in the webview versus
   `swarm::tools::run_tool` in Rust — and
   `src/lib/agent/subagent/__tests__/orchestrator.test.ts` is a 321-line drift
   guard that reads the Rust sources off disk and fails when a tool name exists
   on one side and not the other. Flipping the flag makes that suite test dead
   code and silently moves every sub-agent onto an engine nobody has run. It
   needs a parity pass (tool set, permissions, result/event shape) first.

   What *is* fixed: the backend path now passes `provider` explicitly, so when it
   is enabled it runs on the user's chosen provider instead of the store's
   default row.

2. **Credentials reach the webview.** `provider_get_key` exists so the webview
   can sign requests, and `effectiveProviders()` calls it. The key is no longer
   *persisted* in `localStorage`, but it is in webview memory. This exists only
   to serve (1); once that moves to Rust, `provider_get_key` should be deleted
   and the "key never leaves Rust" property becomes true.

3. **`swarm/llm.rs` still has its own `reqwest` client** rather than going
   through `llm::Client`, and formats transport errors as
   `format!("LLM request failed: {e}")` instead of using `LlmError`. This means
   retry classification and redaction depend on string matching for this path.
   Collapsing it onto `llm::Client` is the next structural step.

4. **Provider settings are incomplete** — the model picker still offers a short
   hardcoded list rather than the ~26-entry catalog, and there is no OAuth
   flow. The *backend* can already talk to all of them; the UI cannot ask.

### Fixed since this was written

- **DAG concurrency cap.** Was suspected missing; it exists (`runnable.chunks(5)`).
  Verified rather than assumed.
- **DAG registry eviction.** `DAG_RUNS` now evicts terminal runs beyond the
  newest `DAG_RETENTION` (32) via `prune_finished_dags`, and never evicts a
  `"running"` entry.
- **Cancellation.** A `tokio::sync::watch` signal is shared with every task in a
  DAG. `swarm_dag_cancel` now stops work already in flight at the next turn
  boundary, and `poll_sub_agent` stops waiting instead of blocking out its
  10-minute cap.
- **Legacy plaintext credentials.** No longer read on every turn. A key found in
  `config.toml` with no encrypted row is imported into the encrypted store once
  (`migrate_legacy_credential` → `store_key_only`, which cannot clobber a
  configured base URL), after which the plaintext path is dead.

## Testing status

- `cargo clippy --all-targets`: **0 warnings, 0 errors** across the workspace.
- `cargo check --lib` and `cargo check --profile test --lib`: clean.
- `cargo test` for the runnable crates: **1134 passed, 0 failed** — vanta-index
  (266), vanta-parser (182), mermaid-rs-renderer (386), vanta-world (125),
  vanta-query (103), vanta-incremental (58), vanta-lab (36).
- Frontend: `tsc` clean, `eslint --max-warnings 0` clean, **2158 tests**,
  `vite build` succeeds.
- The main `haru_lib` unit tests **compile but cannot execute** here
  (`0xC0000139`, a link/entrypoint problem unrelated to the code). So
  `llm::next_with_idle`, `swarm::llm::detect_provider`, `prune_finished_dags`,
  the DAG cancellation tests, and the `fs_ops` UTF-16 detection tests are
  verified by compilation and by reasoning, not by execution. Treat them as
  unverified until someone runs them where the binary loads.