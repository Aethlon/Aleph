# Agent runtime: own the loop

**Status:** Proposed · November 2026

**Decision:** HARU's Rust harness owns the agent loop. No ACP sidecar. opencode is a reference for semantics, not a runtime dependency.

**Providers:** model APIs only (OpenAI, Anthropic, Google, DeepSeek, OpenCode Go, custom endpoints). No harness adapters — Claude Code, Codex, OpenCode CLI and ACP are out of scope.

**Client/control plane:** `docs/AGENT_WINDOW_FIRST_PLAN.md` — the standalone agent window is the primary surface.
**Competitive evidence:** `docs/ORCHESTRATION_COMPETITIVE_REPORT.md` — t3code/Orca/opencode.

---

## 1. Why

The loop is the product. If an external runtime owns sessions, tool calls, permissions, cancellation, compaction, and verification, then HARU owns a shell around someone else's agent. That is the wrong trade.

HARU already has most of the primitives:

| Primitive | Where it lives today |
|---|---|
| Session / task persistence | `apps/desktop/src-tauri/src/sessions/mod.rs` (`agent_tasks`, `agent_task_steps`, `agent_task_inbox`) |
| Admission and drain state | `apps/desktop/src-tauri/src/sessions/drain.rs` |
| Compaction | `apps/desktop/src-tauri/src/agent/compaction.rs` |
| Permissions | `apps/desktop/src-tauri/src/agent/permissions.rs`, `permission_store.rs` |
| Snapshots | `apps/desktop/src-tauri/src/snapshot/` |
| Providers and streaming | `apps/desktop/src-tauri/src/llm/` |
| Tools | `apps/desktop/src-tauri/src/agent_tools/`, `apps/desktop/src-tauri/src/swarm/tools.rs` |
| Events and recording | `apps/desktop/src-tauri/src/agent/harness.rs`, `event_bus.rs` |
| Loop | `apps/desktop/src-tauri/src/agent/run_loop.rs` |

The gap is not capability. It is **ownership of state**. `run_harness_session` keeps the live loop in local variables, so the store cannot replay it, the UI cannot project it, and a restart cannot resume it.

## 2. What is wrong with the current loop

- `run_harness_session` is a single 108 KB entry point; the loop's state is local.
- `sessions/drain.rs` has the right states but is not the loop's source of truth.
- Tool calls are not first-class parts; the UI infers progress from text and ad-hoc events.
- `Outcome` is implicit; retry, compaction, and failure are branches in one function.
- The earlier audit issues are largely fixed in the current loop: canonical argument truncation, cross-position and alternating loop detection (`ActionTracker`), a mutation-aware reset after successful edits, and per-turn world awareness.
- The remaining gap is replayability: loop state lives in locals, tool calls are not durable parts, and restart/undo/the workspace cannot reconstruct a run.

## 3. Target architecture

```text
apps/desktop/src-tauri/src/agent/runtime/
  model.rs       Session · Message · Part · RunState · Outcome · ToolCallState
  store.rs       SQLite repository; append-only parts; replay; migrations
  coordinator.rs one execution per session; join · steer · interrupt · await_idle
  runner.rs      drain loop; assemble; step; settle
  step.rs        one provider attempt; stream; tool batch; retry; compaction trigger
  events.rs      map runtime events onto the existing agent-stream:* / session.* names
```

Reuse, do not duplicate:

- `compaction.rs` for the budget and summarizer.
- `permissions.rs` + `permission_store.rs` for the gate.
- `snapshot/` for pre-edit snapshots.
- `llm/` for provider streaming and retries.
- `swarm/` for sub-agents and DAGs.
- `memory/` for mid-session recall.

`run_loop.rs` becomes a compatibility facade. It calls the runtime and keeps the public command surface stable while the internals move.

## 4. Data model

```rust
struct Session { id, dir, agent, model, status, created_at, updated_at, parent_id }
struct Message { id, session_id, role, created_at }
struct Part {
    id, session_id, message_id, seq,
    kind: PartKind,
    state: PartState,
    data: serde_json::Value,
    created_at, updated_at,
}

enum PartKind {
    Text, Reasoning, ToolCall, ToolResult, Approval,
    Diff, Check, Error, Compaction, Summary,
}

enum PartState { Pending, Running, Completed, Error, Interrupted }

enum Outcome {
    Completed { needs_continuation: bool },
    Retry { error, decision },
    Compacted,
    RecoverFull,
    OutputLimit,
}
```

Rules:

- Parts are append-only except for state transitions. `seq` is the ordering contract.
- A tool call and its result are two parts, linked by `call_id`.
- Diffs and checks are parts, not side tables. A snapshot is referenced by id.
- Writes are transactional per message+parts batch; emit only after the write succeeds.
- The UI never reconstructs state from text; it renders parts.

## 5. Coordinator semantics

One execution per session, and only one.

- `run(session)` joins an active execution or starts one.
- `wake(session, scope)` rings a doorbell. If a drain is running, it drains again before going idle; if idle, it starts.
- `steer` is `wake(scope = steer)`; the prompt is promoted at the next safe boundary.
- `interrupt(session, reason)` stops the fiber, marks open tool parts interrupted, and settles. No new work is admitted after.
- `await_idle(session)` resolves when the session has no pending work.
- The doorbell closes the gap between the last eligibility check and the idle transition.

## 6. Runner and step

```rust
loop {
    let history = store.load_context(session)?;
    let prepared = assemble(history, agent, model, tools, memory)?;

    if needs_compaction(&prepared) {
        compact(&session).await?;
        continue;
    }

    match step(&session, prepared, &cancel).await? {
        Outcome::Completed { needs_continuation: true } => continue,
        Outcome::Completed { .. } => break,
        Outcome::Retry { error, decision } => { backoff(decision).await?; continue }
        Outcome::Compacted => continue,
        Outcome::RecoverFull => { recover(&session).await?; continue }
        Outcome::OutputLimit => { handle_limit(&session).await?; break }
    }
}
```

`step` owns:

- one provider attempt and its stream;
- the tool batch (parallel where safe);
- permission check before execute;
- snapshot before write;
- per-call timeout and cancellation;
- result normalization and truncation;
- retry and compaction decisions returned as `Outcome`.

## 7. Trust gates

- **Permission**: every tool resolves through the registry and the permission service; a risky call blocks on approval.
- **Snapshot**: every write tool captures a snapshot first; undo is a real action.
- **No-progress**: compare non-adjacent turns, normalized arguments, and result hashes. Three repeats warn; five block.
- **Memory**: query recent attempts and constraints before the next tool call, not only at session start.
- **Verification**: a run is complete only when its declared checks pass, unless the user explicitly waives them.
- **Cancellation**: abort settles every open part and leaves the transcript truthful.

## 8. Migration

### Phase 1 — durable core (1–2 weeks)

- Add `agent_sessions`, `agent_messages`, `agent_parts`, `agent_snapshots` tables.
- Write parts from the current loop as it runs; no behavior change.
- Add `runtime/store.rs` and a replay test.
- **Done when** the app can be killed mid-run, restarted, and the same transcript loads.

### Phase 2 — coordinator + runner + step (2–3 weeks)

- Extract the provider turn and tool batch from `run_loop.rs`.
- Wire `sessions/drain.rs` as the admission queue.
- Add `Outcome` and the typed branches.
- **Done when** a double-sent prompt cannot start two runners and cancel settles every open tool.

### Phase 3 — trust (3–4 weeks)

- Permission + snapshot on every write.
- No-progress across five turns.
- Mid-session memory injection.
- Verification gate.
- **Done when** a repeat loop is detected, memory reaches the turn that needs it, and a failing check blocks completion.

### Phase 4 — Orbit (4–6 weeks)

- Rail, stage, and swarm read parts; no UI-only state.
- All six states: idle, running, review, applied, failed, stopped.
- Undo reads the snapshot.
- **Done when** every visible state maps to stored parts and every run can be replayed.

## 9. Compatibility

- Keep the existing event namespaces: `agent-stream:*`, `session.*`, `swarm.dag.*`, `world.*`.
- Add part events; do not rename existing ones.
- Persist before emit. The UI reconnects from the store, not from a live callback.
- Keep `run_harness_session` as the public entry until Phase 2 is green.

## 10. Non-goals

- No ACP, no external agent runtime, no second loop.
- No fork of opencode or Zed.
- No new event system.
- No UI rewrite beyond rendering parts.

## 11. Risks

- SQLite write amplification if every token becomes a part; batch text deltas and persist at part boundaries.
- Provider streaming differences; keep the model provider client behind one internal event enum.
- Windows cancellation and child-process cleanup.
- Migration of existing `agent_tasks` rows; keep a read-only compatibility path.
- Token budget during compaction; test at the real model context limits.

## 12. Acceptance tests

1. Kill the app mid-run; restart; the transcript and open tool calls replay.
2. Send two prompts at once; one runner drains both in order.
3. Cancel during a write; the tool part is interrupted and the file snapshot is intact.
4. Fail a tool; the part is error, the run can retry from that step.
5. Compaction at the limit; the next turn has the summary and the recent window.
6. Repeat the same failing action five times; the runner blocks with a warning.
7. Verification fails; the run cannot enter `applied`.
8. The UI reconnects mid-run and renders the same state from parts.

---

References: `AGENTIC_LOOP_ANALYSIS.md`, `apps/desktop/src/components/agents/`, `docs/UI_STYLE_GUIDE.md`, and the Orbit prototype at `https://research.aethlon.xyz/agent.html`.
