# HARU harness deep design

Companion to `docs/HARNESS_IMPROVEMENT_PLAN.md`. This goes deeper on ACP,
code mode, dynamic budgets, goal state and plan-first editing with Vanta.

---

## 1. ACP in depth

### 1.1 What ACP is

ACP is the **Agent Client Protocol**: JSON-RPC 2.0 over stdio between an editor
(the Client) and an agent process (the Agent). It is the editor↔agent analogue
of LSP. The Client owns the workspace UI, files, terminals and user approvals;
the Agent owns the model loop, tools and plans.

ACP is not MCP. MCP connects an agent to tools/data; ACP connects an editor to an
agent. HARU can support both without conflict.

### 1.2 ACP v1 lifecycle

1. `initialize` — negotiate protocol version and capabilities.
2. `authenticate` — optional auth flow.
3. `session/new` — create a conversation; `session/load` resumes one.
4. `session/prompt` — send a user message; the Agent streams `session/update`
   notifications and eventually returns a stop reason.
5. During the turn the Agent may call Client methods:
   - `session/request_permission` for tool authorization;
   - `fs/read_text_file` / `fs/write_text_file` if the Client offers filesystem;
   - `terminal/create` / `terminal/output` if the Client offers terminals.
6. `session/cancel` interrupts the turn; pending permission requests must return
   `cancelled`.
7. Optional modes via `session/set_mode` (ask / architect / code, etc.).

### 1.3 ACP v2 differences

ACP v2 (preview, November 2026) changes the shape in ways that matter to HARU:

- `session/prompt` only **acknowledges insertion** of the user message and
  returns its `messageId`. Foreground work continues and reports through
  `session/update` `state_update` (`running` / `requires_action` / `idle`) and a
  separate stop reason/state.
- **Plans** are first-class and can be sent/updated/removed by ID.
- **Subagents are baseline child sessions**, each with its own messages, plans,
  tool calls and status.
- **Background work**, replay and retry rules are part of the protocol.
- Clients and Agents negotiate v1/v2 per connection; both should coexist.

This is a better fit for HARU than v1: HARU already has runs, plans, sub-agent
DAGs, background workers and durable turn items.

### 1.4 How HARU maps onto ACP

| HARU | ACP |
|---|---|
| App thread / conversation | ACP session |
| Run | foreground work for a prompt; background runs use state updates |
| Turn items / tool calls | `session/update` message, tool-call and plan updates |
| Plan / task breakdown | ACP plan (v2 by ID) |
| Sub-agent / DAG worker | ACP child session (v2) |
| Permission rule / approval inbox | `session/request_permission` |
| Worktree | session working directory + metadata |
| Checkpoints / review | optional session updates / client commands |
| Cancel / abort | `session/cancel` |
| Remote token | ACP authentication or local auth |

HARU remains the runtime. ACP is a transport adapter that observes the same
`event_bus`, harness commands and approval store as the desktop window.

### 1.5 Server implementation plan

- New `apps/desktop/src-tauri/src/acp/` module, separate from the agent loop.
- Transport abstraction: stdio first; later WebSocket/remote.
- `initialize` version + capability negotiation; support v1 and v2 behind flags.
- Session registry: ACP session id ↔ HARU thread/worktree; load/list/resume.
- Event bridge: `session.*`, `agent-stream:*`, supervision and world events →
  ACP `session/update` (batch deltas, never one notification per token).
- Tool/permission bridge: ACP request → approval store; decision → allow/reject;
  timeout → cancelled (no 120s ghost waits).
- Plans: project durable plan artifacts; v2 plan IDs.
- Subagents: map `delegate`/DAG child sessions to ACP child sessions.
- Cancellation and replay: reuse event-bus ring buffer / durable turn items.
- Security: ACP server is local by default; no external harness import; client
  filesystem/terminal capabilities are optional and permissioned; never forward
  secrets; redact tool output.
- Tests: protocol conformance, v1/v2 handshake, permission cancellation,
  session replay, subagent child sessions, tool-update batching.

### 1.6 What ACP gives HARU

- Distribution: Zed, Neovim, JetBrains and other ACP clients can use HARU's
  native loop.
- Native editor UI: multi-buffer diffs, plans, permissions and review without
  rebuilding an editor.
- A path to “HARU as the agent, your editor as the client” without importing
  Claude Code/Codex/OpenCode CLI.

### 1.7 What ACP does not change

- It is not an external-harness adapter. HARU still owns the loop and tools.
- It adds no new model provider; providers remain OpenAI, Anthropic, Google,
  DeepSeek, OpenCode Go and custom endpoints.
- ACP sessions are not a second state model; they project HARU threads, runs
  and turn items.

---

## 2. Code mode in depth

### 2.1 What it means

Code mode gives the model a **persistent programmable runtime** instead of (or
in addition to) one-tool-per-call. The model writes a small script/cell that
calls read/search/edit/run/test functions, keeps variables, and returns only the
result. One model round trip can do what five tool calls did.

Unharnessed uses one persistent Python REPL with top-level `await`; Anthropic
calls the same idea “programmatic tool calling.” The context win is that
intermediate file contents, logs and loops stay in the runtime, not in the chat
history.

### 2.2 HARU code-mode design

- Opt-in tool `code_mode` backed by a persistent Python process (uv-managed
  venv) or a TS worker; expose a `haru` module:
  `read`, `search`, `edit`, `write`, `run`, `git`, `vanta`, `memory`, `test`.
- Every primitive reuses the same permission/path/command gate as the structured
  tools. Code mode must not become a sandbox escape.
- Persistent namespace + variables; top-level await; background tasks; output
  caps (1 MiB) and streaming attribution.
- Real interrupt/cancel; kill child processes; snapshot before writes.
- Trace each primitive call as a normal turn item so review/audit still works
  even though the model wrote a loop.
- Keep structured tools for small edits, approvals and weaker models.

### 2.3 Where it helps most

- bulk reads/searches over many files
- log analysis and test triage
- mechanical multi-file refactors
- data transformations and generated fixtures
- repeated verification loops

It is a poor fit for a one-line edit or a change that needs fine-grained review
of every action. Measure turns, tokens, tool errors and review quality before
enabling by default.

---

## 3. Dynamic budgets and goal state

### 3.1 No arbitrary turn cap

Turn count is a poor proxy for task size. Replace it with:

1. **Task estimate** from the plan: files/symbols, uncertainty, tests, repo
   size, risk, provider/model. Vanta supplies symbol/file counts and blast
   radius.
2. **Soft budget** per class:
   - Quick: small edit, one file, known tests.
   - Standard: a few files, one subsystem, one verification loop.
   - Deep: multi-file/refactor, unknown code, migrations.
   - Goal: an objective, not a diff; no turn/time ceiling.
3. **Extensions**: the agent can request more budget with evidence (“3 files
   changed, tests failing on 2; need one more cycle”). Small deltas auto-approve;
   large ones ask the user.
4. **Hard safety**: provider quota, cost rate, wall-clock watchdog against
   runaway spend. These are not task budgets; they are safety rails.

### 3.2 Goal mode

```text
planning -> executing -> verifying -> achieved
                    \-> blocked (with evidence)
                    \-> cancelled (user)
```

- No turn/time ceiling while progress is measurable.
- A **goal reviewer** audits every N turns: objective, evidence, tests, diff,
  remaining risks. It can request a different strategy.
- **Blocked** requires evidence, not a hunch:
  - missing credential/access/permission,
  - impossible or contradictory specification,
  - external dependency down,
  - repeated no-progress across strategies,
  - required human decision.
- On blocked: stop, state the exact blocker, list options, do not fake success.
- Durable goal state: pause/resume/clear; resume after restart.
- User can always pause/stop. In goal mode the user is the ceiling, not a timer.

### 3.3 Progress and failure signals

Track per review window:

- files changed / tests run / tests newly passing
- new evidence vs repeated reads
- same error repeated
- permission/credential blockage
- context growth and cost rate
- plan steps completed vs revised

If two consecutive reviews show no measurable progress, trigger a strategy
review. If three show none, mark blocked with evidence rather than spinning.

---

## 4. Plan-first editing with Vanta and subagents

Vanta is HARU's code intelligence layer. Use it at three points:

1. **Before planning:** `vanta digest`, graph search/query, god nodes,
   communities, `blast` radius, tests and imports.
2. **During planning:** resolve symbols and callers, map tests to files, identify
   invariants; produce the plan schema below.
3. **After editing:** blast-radius check, diagnostics, tests, review sensors.

### 4.1 Plan schema

```json
{
  "goal": "one sentence",
  "non_goals": ["..."],
  "invariants": ["..."],
  "assumptions": ["prove or remove"],
  "files": [
    { "path": "...", "symbols": ["..."], "reason": "...", "change": "..." }
  ],
  "tests": ["..."],
  "risks": ["..."],
  "verification": ["command or sensor"],
  "rollback": "checkpoint / revert path"
}
```

Line numbers may be stale. Plans bind to **symbols and file paths**; the editor
re-reads the file before applying a patch. If the symbol moved or the file
changed, abort and re-plan rather than editing blind.

### 4.2 Subagent topology

Do not delegate the whole task. Deploy focused subagents with clean contexts:

| Subagent | Output |
|---|---|
| Cartographer | repo map, entry points, build/test commands, conventions |
| Locator | exact files/symbols for the task, with graph evidence |
| Risk analyst | callers, blast radius, migrations, edge cases |
| Planner | symbol-anchored edit plan + verification gates |
| Verifier | independent test/check run and acceptance report |

The parent keeps the goal and the final edits. These subagents run in parallel
where independent and return compressed artifacts, not raw logs. In ACP v2 they
appear as child sessions.

### 4.3 Plan quality metrics

- Predicted files vs actual edited files (precision/recall).
- Tests discovered vs executed.
- First-edit success without rework.
- Plan review verdict and number of revisions.
- Blast-radius misses found by the verifier.

A plan that names a file/symbol it cannot resolve is invalid. A plan that
invents line numbers is invalid. A plan with no verification gate is invalid.

### 4.4 Vanta operational rules

- Pin **Vanta 0.3.3**.
- Do not run a separate `vanta index` while the app is live on the same store;
  coordinate through the app's index service or a shared lock.
- Prefer lazy graph build/snapshot reads at session start; never block startup on
  a full reindex.
- Cache graph results per revision; invalidate on edits.
- Treat Vanta as read-only intelligence for the agent; the agent edits through
  normal gated tools.

---

## 5. Acceptance tests for this design

- ACP v1: Zed/Neovim creates a session, sends a prompt, sees streaming updates,
  approves/denies a tool, cancels and resumes.
- ACP v2: plan IDs, `requires_action`, subagent child sessions, background work
  and replay.
- Goal mode: an objective runs past the standard budget, survives a restart,
  and ends only on achieved or evidenced blocked.
- Budget extension: the agent requests more budget with evidence; small deltas
  auto-approve; large deltas ask.
- Planning: predicted files/symbols match the actual edit set within agreed
  precision; no invented line-number edits.
- Code mode: one cell replaces a multi-call read/search/edit/test sequence with
  fewer tokens, while every primitive still appears in the audit trace.
- Hard-22: correctness remains 22/22; median turns and tokens fall by at least
  40%; zero stage-only loops and zero max-turn failures.
