# Alephcode loop analysis — what to take, where Aleph excels

Source: read-only audit of `C:\Users\jenit\Desktop\Alephcode` (OpenCode-lineage
TS monorepo) vs `HARU/apps/desktop/src-tauri/src/agent/`. Evidence-based;
function names verified in source.

## How Alephcode's loop works (the parts that matter)

- **One step = one streamed LLM call from reloaded history**; no in-memory
  tool loop. A coordinator coalesces wake signals into one fiber per busy
  period; a step owns the provider stream plus its tool fibers.
- **Typed message/part model**: user/synthetic/system/assistant/compaction
  entries; assistant content is text/reasoning/tool parts with a full lifecycle
  (`streaming → running → completed|error`), snapshot of touched files per
  step, retry info, and time breakdown (created/firstToken/streamed/completed).
- **Durable event taxonomy with ephemeral deltas**: Step/Text/Reasoning/Tool
  Started/Ended/Success/Failed are replayable; deltas are ephemeral, batched
  at 100 ms. Tools fork on `tool-call`; local execution starts only after the
  durable `Tool.Called` publishes.
- **Interruption**: write-ahead claim released on success/user-interrupt,
  preserved on shutdown/crash → restart resume; cooperative tool cancel with a
  5 s window, then interrupt; unsettled tools are settled explicitly.
- **Retry policy**: exponential 2→10 s cap ×10 jittered, `Retry-After` capped
  at 15 min, separate 1 h budget for unreachable hosts, cert failures never
  retried; durable `RetryScheduled` events.
- **Mid-run queueing**: a durable inbox per session with `steer` vs `queue`
  delivery; steered compaction ordered before steered prompts; exactly one
  queued item promoted at idle; promotion resets the step allowance.
- **Compaction**: background precompute starts 60k tokens before the ceiling
  while the prompt cache is alive; the held summary swaps in only if the kept
  tail fits; overflow shrinks in stages (0.85→0.35, transcript levels);
  tool outputs pre-truncated to 2k lines/50 KiB with the full text saved to a
  file and a marker pointing at it.
- **Context accounting**: per-bucket estimates auto-calibrated against the
  provider-reported prompt delta (ratio clamped 0.3–3.0).
- **Permissions**: allow/ask/deny with saved rules, `always` auto-allows
  pending matches, reject-with-feedback continues the run as a correction.
- **Subagents**: always background, return immediately, deliver durable
  results to the parent, depth-limited, permission-checked.

## Take now (mapped to Aleph files)

| Mechanic | Lands in |
|---|---|
| Background precomputed compaction with cache-aware swap-in | `agent/compaction.rs` |
| `steer` vs `queue` delivery + inbox planner priorities | `agent/mailbox/steer.rs` + `QueuedSteer` |
| `ToolState.streaming` + durable input boundaries + ephemeral deltas | `agent/runs.rs` tool events |
| Cooperative per-tool cancel (5 s then interrupt) | `agent/kernel/tools.rs` cancel spec |
| Retry taxonomy (unreachable 1 h, cert no-retry, Retry-After cap) | retry policy + classification |
| Save full tool output to file + marker line | `swarm/tools.rs` truncation |
| Context-usage delta calibration vs provider prompt tokens | `compaction.rs` token estimates |
| Automation triggers at/every/cron/event + expires/timeout + leader lease | `scheduled_tasks.rs` |

## Where Aleph already exceeds it — and 5 moves to excel further

Aleph's pure kernel transitions (settled runs absorb late signals), the
Execution Ledger (evidence-cited acceptance; compile proves nothing), the
fenced per-agent mailbox, the monotonic run deadline spanning every phase, and
progressive compaction that never mutates the original transcript are all
ahead of the reference.

1. **Ledger-gated automation**: a scheduled run succeeds only if its ledger
   criteria cite current evidence; otherwise `needs-review`.
2. **Fenced automation claims**: every fire claims through the mailbox fencing
   token so leader failover can never double-run an action.
3. **Hybrid compaction**: Aleph's stages 1–3 free, background summary only at
   stage 4, swap-in guarded by ledger file citations still resolving.
4. **Verification-aware queue promotion**: queued prompts promote at idle only
   after verification settles or the user steers; show the blocking reason.
5. **Full run-history timelines** per automation (outcome filter, per-run
   diff/tools/ledger drill-in) — the reference shows only the last run.

## Automation panel enhancement list (grounded)

Master–detail layout (sidebar + inspector, stacked on narrow), separate
empty/loading/failed/no-results states, status pill set
(running · live · failed · expired · paused · done), Run now hidden for event
triggers, Pause/Resume swap, delete confirm, "Fix in session" on failure
cards, relative+absolute times with TZ tooltip, next-due countdown, event
filter args in a tooltip, automation sessions folded out of the home list.
