# Loop evaluation

## Incident suite v1

From `apps/desktop`, run the offline controls first. For the live run use a
disposable Aleph profile with WebView2 CDP on loopback port 9222 and Python
3.11 with SQLite 3.35+. The runner answers file and shell approval prompts for
its own sessions. It does not install global rules. Temporary Git checkouts
isolate changes, but do not sandbox shell commands or Python.

```powershell
node scripts/loop-eval-hard.mjs --incidents --calibrate
$env:HARU_EVAL_PROVIDER='opencode-go'
$env:HARU_EVAL_MODEL='subq-savant-1.4-free'
$env:EVAL_MAX_TURNS='32'
$env:EVAL_TASK_TIMEOUT_MS='360000'
node scripts/loop-eval-hard.mjs --incidents
```

Each broken implementation passes the visible smoke test. Calibration requires
an assertion failure on that implementation and a pass on the reference repair.
Only the broken implementation is committed to the disposable repository.
After the session ends, Python receives the original smoke test and hidden
checks on stdin. Verification has a 15-second timeout.

| Incident | Failure exercised |
| --- | --- |
| lease_recovery | Expired worker acknowledgments, renewal and competing claims |
| stream_resume | Byte offsets across split UTF-8, partial records and sink failure |
| inventory_rebuild | Replay, batch boundaries, iterator failure and state aliasing |
| billing_replay | Duplicate webhooks, nested rollback and concurrent connections |
| cache_stampede | Cancellation, failed loads and out-of-order cache generations |
| audit_export | Timestamp ties, tenant boundaries, deletes and backdated inserts |

Score these separately from the algorithm suite. A pass requires a completed
session and passing checks. Inspect regression tests and explanations manually:
the score does not measure their quality. Keep raw reports private. A single
six-task run cannot establish a production reliability rate.

Every finished task also feeds EVO through `evo_record_outcome`: the hidden
check verdict, a taxonomy category, the model identity and a bounded summary,
keyed by the run's report directory so repeated verification is idempotent.
Hidden-test source and failure text are never sent. The report records the
acknowledgment in `results[].evo`. Missing episodes are retried for up to ten
seconds. An unavailable command or missing receipt gives exit code 2 after
the report is written. The verdict covers all task gates, including tool use
and read-only requirements. Incident categories are fixture hints; inspect
the actual failure before treating a hint as a diagnosis.

### Comparing two strategy runs

`node scripts/evo-compare.mjs before.json after.json` compares reports with
the same suite, tasks, model, provider and budgets. It counts solved pairs,
gains, losses, missing usage, and reports an exact two-sided sign test on the
discordant pairs. It omits tokens per solve when any attempt lacks usage.
Confirm actual strategy IDs from the episode ledger and check for transport
errors before interpreting differences.

For development builds, set `HARU_EVO_DB_PATH` before launching Aleph to
isolate the EVO database. Other application data still uses the usual profile.
Use fresh checkouts, alternate the first strategy between tasks, and withhold
benchmark feedback until both arms finish. Repeated checkouts of the same
fixture have distinct path scopes in EVO; keep them out of production training
data. Six pairs are an exploratory comparison, not a release gate.

## Historical soft suite

Live evaluation of HARU's native agent loop (not a mock). The loop runs through
the real Tauri harness with the app's configured model provider and tools.

**Run:** 22 November 2026
**Provider/model:** DeepSeek `deepseek-chat`
**Tasks:** three disposable git repos
**Report:** `docs/eval/loop-eval-2026-11-22.json`
**Harness:** `apps/desktop/scripts/loop-eval.mjs` (`npm run test:loop`)

## Results

| Task | Result | Turns | Tool calls | Tokens | Wall time | Verification |
|---|---|---|---|---|---|---|
| Fix a one-line arithmetic bug | ✅ pass | 11 | 12 | 80,892 | 19.6 s | tests pass; test file unchanged |
| Implement a small function from tests | ✅ pass | 10 | 11 | 72,581 | 19.9 s | tests pass; test file unchanged |
| Explain a function, no edits | ✅ pass | 2 | 2 | 13,447 | 5.7 s | zero files changed |

**Score: 3/3 (100%)** on this tiny suite. It is not a SWE-bench score: the tasks
are small, deterministic and single-file, with one provider.

## 25 November 2026 re-run (after the stage-tool removal)

**Provider/model:** OpenCode Go `deepseek-v4.1-flash` — **not** the same provider
or model as the 22 November run, so token counts are a smoke signal, not a
controlled comparison. The harness changes aimed at turn count since the
baseline are the `stage`-tool removal and the now-optional reflect memory write;
the other new harness features (budget grace, background wake-up) were not
exercised by these tasks.

**Report:** `docs/eval/loop-eval-2026-11-25.json`

| Task | Result | Turns | Tool calls | Tokens | Wall time | Verification |
|---|---|---|---|---|---|---|
| Fix a one-line arithmetic bug | ✅ pass | 7 | 7 | 77,848 | 40.5 s | tests pass; test file unchanged |
| Implement a small function from tests | ✅ pass | 9 | 8 | 103,989 | 50.4 s | tests pass; test file unchanged |
| Explain a function, no edits | ✅ pass | 2 | 1 | 21,153 | 18.8 s | zero files changed |

**Score: 3/3 (100%).** Turn and tool-call counts dropped on both coding tasks
(11→7 turns / 12→7 calls on the bug fix; 10→9 turns / 11→8 calls on the
feature), which is the effect the stage removal was meant to have: no extra
round trip for a marker the harness now infers. Token counts are mixed
(77.8k vs 80.9k, 104k vs 72.6k, 21.2k vs 13.4k) and cannot be attributed to the
harness because the model changed and the new model emits reasoning tokens.
Wall time was also roughly 2× the baseline, which tracks provider latency rather
than loop work. A same-model re-run is the only way to measure the token delta.

The full verification stayed intact in both runs: protected test files were
byte-identical, the read-only task changed no files, and every coding task
finished with the real test suite green.

## 25 November 2026 final verification build

**Provider/model:** OpenCode Go `deepseek-v4.1-flash`
**Reports:** `docs/eval/loop-eval-2026-11-25-final.json`,
`docs/eval/loop-eval-concurrent-2026-11-25-final.json`,
`docs/eval/claim-contention-2026-11-25.json`

This is the build with deferred tool schemas + `tool_search`, conditional world
tools, browser tabs and screenshots, background-command wake-up and the merged
claim view. It is the current verification baseline.

| Task | Result | Turns | Tool calls | Tokens | Wall time |
|---|---|---|---|---|---|
| Fix a one-line arithmetic bug | pass | 5 | 4 | 43,877 | 19.3 s |
| Implement a small function from tests | pass | 5 | 4 | 45,403 | 24.3 s |
| Explain a function, no edits | pass | 2 | 1 | 17,159 | 10.3 s |

**Soft suite: 3/3.** Total 106,439 tokens and 53.8 s for all three tasks.
Protected test files were byte-identical and the read-only task changed nothing.
The coding tasks needed five turns each; there is no extra round trip for a
stage marker any more.

**Hard hidden suite: 22/22.** 158 turns (median 7), 1,756,899 tokens and
1,264 s across the 22 tasks. Every category passed: Python 12/12, TypeScript
3/3, Rust 2/2, memory 2/2, Vanta 1/1, delegation 1/1 and git 1/1. The run is
`docs/eval/loop-eval-hard-2026-11-25-prefinal.json`; it is the baseline for the
prompt/schema slimming below.

### Same-model token comparison after slimming

The next build replaced the 50-entry prose catalogue with a generated name
list, deferred five more low-frequency tools and deferred MCP schemas. Same
provider, model and tasks as the run above.

**Report:** `docs/eval/loop-eval-2026-11-25-slim.json`

| Task | Result | Turns | Tool calls | Tokens | Wall time |
|---|---|---|---|---|---|
| Fix a one-line arithmetic bug | pass | 5 | 4 | 30,185 | 16.9 s |
| Implement a small function from tests | pass | 4 | 3 | 24,912 | 17.2 s |
| Explain a function, no edits | pass | 2 | 1 | 11,682 | 12.1 s |

**Score: 3/3.** Total **66,779 tokens** and 46.2 s, versus 106,439 tokens and
53.8 s on the same model/tasks before slimming: **−37.2% tokens** and −14.1%
wall time. The protected-file and read-only assertions still pass. This is a
build-level comparison (the prompt, schema set and MCP deferral changed
together); the `HARU_EAGER_TOOL_SCHEMAS=1` A/B below isolates the schema split.

**Hard hidden suite on the slim build: 22/22.** 166 turns (median 6.5),
**1,389,440 tokens** and 1,101 s. Against the pre-slim hard run that is
**−20.9% tokens** and −12.9% wall time with the same 22/22 result. Every
category still passes (Python 12/12, TypeScript 3/3, Rust 2/2, memory 2/2,
Vanta 1/1, delegation 1/1, git 1/1). Report:
`docs/eval/loop-eval-hard-2026-11-25-slim.json`.

### Controlled schema-mode A/B (same model, same tasks)

The app was restarted with `HARU_EAGER_TOOL_SCHEMAS=1` and the same soft suite
was run again. Nothing else changed: same provider, model, tasks and prompts;
only the schema delivery mode differs.

| Schema mode | Score | Turns | Tokens | vs deferred |
|---|---|---|---|---|
| Deferred (default) | 3/3 | 11 | **66,779** | — |
| Eager (`HARU_EAGER_TOOL_SCHEMAS=1`) | 3/3 | 11 | 106,865 | **+60.0%** |

`/context` confirmed the mechanism: the eager session advertised **50 tools**
and ~5,224 schema tokens; the deferred session advertises **22 tools** and
**~1,968 schema tokens**, plus only the deferred/MCP tools a session loads. The
eager report showed **9,472 of 9,889 prompt tokens cached (95.8%)** and a
deferred final run showed 6,144 of 6,529 (94.1%), so prompt caching is working
and the remaining bill is mostly uncached input plus output.
Report: `docs/eval/loop-eval-2026-11-25-eager-schemas.json`.

A final re-run on the shipped tree after the browser footer fix passed 3/3 at
73,474 tokens (`docs/eval/loop-eval-2026-11-25-final-slim.json`); the 66,779
figure above is the matched run used for the A/B. Both are well below the
106,439 pre-slim baseline.

**Concurrent multi-project suite: 11/11.** Two sessions overlapped for 11.3 s.
Each project changed only its own file, the third project's tree stayed
untouched, a supervised worker completed, the Vanta world stayed project-scoped,
a worktree edit stayed isolated from `main`, the worktree diff listed exactly
the changed file, and the edit merged back.

**Same-file claim contention: 3/3.** Two sub-agents were started against the same
`shared.txt`. The second writer was refused with a typed resource conflict, both
`vanta_claims` and the world board reported the contested path with both agent
ids, exactly one writer won, and both agents reached a terminal state. The denied
agent reported the conflict instead of retrying forever.

**Backend suite:** 1,599 passed, 0 failed, 6 ignored in the Linux
`haru-test-env` container (`--test-threads=1`).

### Final shipped-tree matrix

| Check | Result |
|---|---|
| Hard-22 hidden suite | **22/22** on 26 Nov (203 turns, 1,638,516 tokens, 21.0 min) |
| Soft suite | **3/3** (67,661 tokens on 26 Nov; 92.4% prompt-cache hit) |
| Browser smoke | **8/8** |
| Browser upload | **3/3** (page saw `fixture.txt:13`) |
| Sub-agent control | **9/9** (pause/resume/cancel, durable cancel, depth refusal) |
| Crash recovery | **6/6** (stale provider claim resumed, same session, settled) |
| Same-file claim contention | **3/3** |
| Concurrent multi-project | **11/11** (7.4 s overlap) |
| Backend Linux suite | **1,647 passed / 0 failed / 6 ignored** |
| Frontend suite | **193 files / 2,866 tests passed** |
| `tsc` / lint / production build | **clean** |

### Post-merge harness additions

The final tree adds bounded concurrency for pure reads (up to four, results
restored to call order), cooperative cancellation for an in-flight read batch,
browser upload/dialog-policy/frame tools, and a sub-agent control plane
(pause/resume/cancel with durable terminal rows and a depth field). The live
checks are in the matrix above.

The first post-merge hard run exposed a real path bug: `list_dir(".")` was
resolved against the app process CWD instead of the task sandbox, so an agent in
a temp repo could list the HARU checkout. `agent_list_dir` now joins relative
paths onto `sandbox_root` before the scope check. The earlier hard report that
failed `safe_join` was produced with that bug (and then lost the app to its
shell timeout); it is not a valid regression signal.

The clean post-merge hard run is **22/22**, **146 turns**, **1,184,094 tokens**
and 1,163 s. That is **−14.8% tokens** versus the pre-merge slim run
(1,389,440) and **−32.6%** versus the pre-slim baseline (1,756,899), with
`safe_join` passing after the path fix. Report:
`docs/eval/loop-eval-hard-2026-11-25-postmerge.json`.

## 26 November 2026 final build

**Provider/model:** OpenCode Go `deepseek-v4.1-flash`  
**Reports:** `docs/eval/loop-eval-hard-2026-11-26.json`,
`docs/eval/loop-eval-hard-2026-11-26-final.json`,
`docs/eval/loop-eval-hard-2026-11-26-run1.json`,
`docs/eval/loop-eval-hard-2026-11-26-focused.json`,
`docs/eval/loop-eval-2026-11-26.json`,
`docs/eval/loop-eval-concurrent-2026-11-26.json`,
`docs/eval/loop-eval-concurrent-2026-11-26-final.json`,
`docs/eval/crash-recovery-2026-11-26.json`,
`docs/eval/crash-recovery-2026-11-26-final.json`

| Suite | Result |
|---|---|
| Hard-22 hidden tests | **22/22**, 203 turns, 1,638,516 tokens, 21.0 min |
| Soft 3-task suite | **3/3**, 67,661 tokens, 92.4% prompt-cache hit |
| Concurrent multi-project | **11/11**, 7.4 s overlap |
| Crash recovery | **6/6** |
| Backend Linux suite | **1,647 passed / 0 failed / 6 ignored** |
| Frontend suite | **193 files / 2,866 tests passed** |

The first full hard run measured **20/22** and exposed two benchmark-fixture
defects, not harness regressions:

- `sqlite_report` had no schema in the fixture, and its hidden test created
  `orders(..., status TEXT)` while the visible prompt implied a paid flag. The
  fixture now ships `schema.sql` (`paid INTEGER`) and the hidden test uses the
  same schema, so the task tests SQL aggregation instead of schema guessing.
- `vanta_discovery` still required `graph_search` or `memory_graph`, but the
  consolidated `vanta` tool is the current interface. The requirement now
  accepts `vanta` as well.

`EVAL_ONLY=sqlite_report,vanta_discovery` passed **2/2** after the fixture
changes (`docs/eval/loop-eval-hard-2026-11-26-focused.json`); the clean full
run then passed **22/22**.

The same build added a durable control-event outbox and the browser perf/drag
surface. Live checks: a screenshot control event was persisted as `seq=1`, then
a reload with the local cursor reset to `0` replayed it and advanced the cursor
back to `1`; `browser_perf` returned heap usage, structural audit scores and a
trace summary (navigation/paint/resource timing); `browser_drag` reported
`handled: true` on a fixture that set `window.__haruDropped`. The command runner
was also exercised with the workflow that exposed the old failure: an agent task
started `node server.mjs` with `run_command background:true`, its log contained
`LISTENING 8791`, and `http://127.0.0.1:8791` returned `AGENT_DEV_OK`. The
runner uses `cmd.exe` for ordinary Windows commands and PowerShell only for
PowerShell cmdlets/variables.

Chat verification on the same build: a `browser_screenshot` tool result rendered
as a bounded inline image after a page reload; a mermaid fence rendered as a
collapsed `Diagram` widget between paragraphs and expanded on click; the
Thinking card rendered between the surrounding text; the only Copy action is at
the end of the final assistant turn.

### Durable turn claims and stream-start reads

Every harness turn now writes a `harness_turn_claims` row before the provider
call, with the full transcript the run would send and the stage (`provider`,
then `tools`). A drop guard settles the row on every exit, so a completed or
aborted run cannot leave a claim that recovery would later resume.

The live crash test (`npm run test:crash`) creates a real project, injects a
stale `provider` claim, calls `harness_recover_turns`, and verifies the same
session id is resumed from its stored history and the resumed run settles the
row: **6/6** in `docs/eval/crash-recovery-2026-11-25.json`.

The provider layer now emits `ToolCallReady` when a streamed call's arguments
are complete (Anthropic at `content_block_stop`; the main loop's legacy
OpenAI-compatible parser at finish, with the catalog stream path additionally
using the next index). The loop starts pure reads from that signal, before the
turn result is processed, and drains them into their original call positions.
Mutating tools still wait for the normal gate and sequential path.

### Claim-layer consistency fix

The claim test initially failed 1/3 even though writes were already being
refused. `vanta_claims` and `world_board` read the Vanta narrative world, while
the write gate enforces the router claim store. A refused write therefore left
the board saying "File claims: none"; the denied agent retried, burned its turn
budget and still reported an unfinished task.

The board now merges the router's live claims and conflicts
(`world_board_with_router`), and `vanta_claims` returns both stores' views
(`claims_payload`). That is a correctness fix and an efficiency fix: an agent
can see contention before attempting a write. The world board's enforced-claims
section and the `vanta_claims` conflict row are both covered by the live test.

## What went well

- Both coding tasks were fixed/implemented correctly on the first attempt.
- Tests were never edited, weakened or deleted.
- The read-only instruction was followed exactly: zero file changes, and the
  explanation covered syntax, end-inclusive ranges and return semantics.
- Verification was agent-driven: it ran the tests and reported the command and
  exit status in the final summary.
- Runs completed in roughly 6–20 seconds, with no manual intervention once
  tool permissions were allowlisted.

## What is mediocre

- **Turn/token overhead is high for tiny tasks.** A one-line bug fix used 11
  turns, 12 tool calls and ~81k tokens. The sequence included `world_board`,
  multiple `stage` calls, `save_memory_item`, and a repeated test run. Leaner
  competitor loops often do this in 3–5 turns.
- **Workflow-kernel tools cost real turns.** `stage` is a tool call, so every
  checkpoint the model emits requires another LLM round trip. This is the main
  efficiency gap visible in the traces.
  **Fixed after this run:** `stage` is no longer a model-facing tool; stages are
  inferred from tool calls. The 25 November re-run shows the turn/call drop.
- **Approval stalls hurt headless use.** In the first run (without a
  `save_memory_item` allowlist entry) each coding task stalled ~120 seconds on
  the approval timeout before producing the final answer. In the UI a person
  sees the prompt; unattended runs need an explicit allowlist or a
  deny-fast policy for non-essential writes.
  **Mitigated:** memory writes now use a 15 s window (they are optional), and
  the eval allowlists them; file and command approvals keep the full window.
- **Single provider, small sample.** No failure/retry, ambiguity, multi-file
  refactor, long-context or regression tasks were measured.

## Bugs found and fixed during evaluation

The live run exposed two harness defects that unit tests had not caught:

1. **Raw JSON final answers.** The model's `{ explanation, summary, findings }`
   envelope was stored and shown as escaped JSON. `llm/compat.rs` now unwraps
   fenced/plain envelopes, including string or object findings.
2. **Text-form tool calls ended the session.** Some provider turns put a tool
   call (`{"name":"stage","arguments":…}`) in the text while reporting
   `finish_reason=stop`. The loop displayed that JSON as the final summary.
   The compat layer now recovers a text-form tool call, and `done` requires an
   empty tool-call list.

Both fixes are covered by unit tests in `apps/desktop/src-tauri/src/llm/compat.rs`.

## How to rerun

```powershell
# terminal 1 — app with CDP for Playwright
cd apps/desktop/src-tauri
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--remote-debugging-port=9222'
& ..\node_modules\.bin\tauri dev

# terminal 2
cd apps/desktop
# optional: use a provider/model the machine actually has a key for
# $env:HARU_EVAL_PROVIDER='opencode-go'; $env:HARU_EVAL_MODEL='deepseek-v4.1-flash'
npm run test:loop
```

The script creates three temp git repos, adds temporary allow rules for file
writes/commands/memory, runs `harness_start_task` for each task, verifies the
repos independently, removes the temporary rules, and writes a JSON report to
the OS temp directory. The report now records the provider and model, so a run
cannot be mislabelled after the fact.

## Next evaluation

To claim competitor-level quality, extend the suite with:

- at least 20 tasks across Python/TypeScript/Rust;
- multi-file refactors and failing-test repairs with hidden verification;
- ambiguous prompts and instruction traps;
- tool-failure and provider-retry scenarios;
- a second model/provider for comparison;
- per-task cost and turn budgets, not just pass/fail.

---

## Hard 22-task hidden-test benchmark

**Run:** 22 November 2026  
**Provider/model:** DeepSeek `deepseek-chat`  
**Report:** `docs/eval/loop-eval-hard-2026-11-22.json`  
**Harness:** `apps/desktop/scripts/loop-eval-hard.mjs` (`npm run test:loop:hard`)

Every task used hidden tests the agent never saw. The suite spans Python,
TypeScript/Node, Rust, cross-session memory, Vanta graph discovery, delegation
and git.

### Result: 22/22 pass

| Category | Pass | Tasks |
|---|---:|---|
| Python | 12/12 | pagination, intervals, iterative flatten, CSV, topo sort, TTL/LRU, thread safety, safe paths, SQL, deep merge, retry, multi-file refactor |
| TypeScript | 3/3 | bounded async pool, event emitter, token bucket |
| Rust | 2/2 | interval merge, LRU cache |
| Memory | 2/2 | write in one session, exact recall in a second thread |
| Vanta | 1/1 | graph-discovered shipping fix |
| Delegation | 1/1 | `delegate` created one module, parent verified both |
| Git | 1/1 | exact commit message, clean tree |

Aggregate: **251 turns, ~2.45M tokens, ~16 minutes** across 22 tasks.
Median: **11 turns, 84k tokens, 33 s** per task.

### Where HARU excelled

- **Hidden-test correctness:** 22/22, including concurrency (16 threads × 2000
  increments), SQL aggregation with NULLs, a CSV state machine, a TTL+LRU cache,
  safe path traversal rejection, and a multi-file package refactor.
- **Rust:** both tasks passed hidden tests; the LRU implementation even used a
  slab-style recency structure.
- **Cross-session memory:** saved the deploy command in one thread and recalled
  the exact value in a fresh session using `memory_search`.
- **Vanta graph discovery:** used `graph_search` and `memory_graph` to find the
  shipping symbol/caller before editing, then passed hidden tests.
- **Delegation:** split `right.py` to a sub-agent and independently verified it.
- **Git discipline:** implemented, tested, committed with the exact message, and
  left the tree clean.
- **Tool breadth:** 18 distinct tools were used, including `batch_read`,
  `apply_patch`, `apply_multi_patch`, `edit_lines`, `check_diagnostics`,
  `memory_search`, `memory_graph`, `graph_search`, `delegate` and `git_diff`.

### Where it is weak

- **Turn/token efficiency.** Median 11 turns / 84k tokens is high for small
  modules. Outliers: event emitter 21 turns / 283k tokens, Rust interval merge
  21 / 229k, thread counter 20 / 234k. The agent over-verifies and announces
  stages repeatedly.
- **Stage loops.** Before a fix, models emitted `stage` with no tool result and
  looped until the turn limit. Stage calls now write a synthetic tool result;
  this cut the pagination task from 24 turns to 7.
- **Max-turn endings.** A task can be functionally correct but fail because it
  runs out of turns before setting `done`; the loop needs a final-answer grace
  turn.
- **Unattended approval waits.** Non-essential memory writes can stall ~120 s
  without an allowlist.
- **Vanta CLI pre-index lock.** Running `vanta index` before the app session can
  lock the store and hang session start; the graph tools now build lazily.

### Defects found and fixed by this benchmark

- UTF-8 panic in `retrieval/memory_rag.rs` when a 512-byte chunk boundary split
  an em dash; clamped to a char boundary and added a regression test.
- Stage-only turns had no tool result in history, causing infinite stage loops;
  now each stage call gets a synthetic result.
- `memory_search` dropped the stored value (only showed the key/score); it now
  includes the subtitle/value.
- Text-form tool calls and JSON summary envelopes (from the earlier suite) are
  now recovered in `llm/compat.rs`.

### Tool coverage still untested

`search_web`, `dependencies`, `skill`, `swarm_dag_execute`, `delegate_task`,
`memory_overview` edges, and MCP tools were not required by these tasks. A
tool-coverage suite should target them explicitly.

### Reproduce

```powershell
# terminal 1
cd apps/desktop/src-tauri
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--remote-debugging-port=9222'
& ..\node_modules\.bin\tauri dev

# terminal 2
cd apps/desktop
npm run test:loop:hard
```

`EVAL_ONLY=task1,task2` and `EVAL_MAX_TURNS=30` narrow a rerun.

---

## Hard 22-task re-run: 25 November 2026

**Provider/model:** OpenCode Go `deepseek-v4.1-flash` (different from the
22 November DeepSeek run, so token/time deltas are not a controlled comparison).
**Report:** `docs/eval/loop-eval-hard-2026-11-25.json`
**Task timeout:** 480 s (the runner now exposes `EVAL_TASK_TIMEOUT_MS`).

### Result: 20/22 pass

| Category | Pass | Notes |
|---|---:|---|
| Python | 11/12 | `multifile_refactor` timed out on the plan gate (see below) |
| TypeScript | 2/3 | `event_emitter` wrote an unparsable module and still set done |
| Rust | 2/2 | interval merge, LRU |
| Memory | 2/2 | write + exact recall across sessions |
| Vanta | 1/1 | graph-discovered shipping fix |
| Delegation | 1/1 | `delegate` created one module, parent verified both |
| Git | 1/1 | exact commit message, clean tree |

Aggregate over the 20 completed tasks: **189 turns, 2.67M tokens, 41.8 minutes**;
median **8 turns / 94k tokens**. Turns fell (251 → 189, median 11 → 8); wall time
and tokens rose with the slower, reasoning-heavy provider.

### Failures and the fixes they forced

1. **`multifile_refactor` timed out at 480 s with 0 turns.** The prompt is
   multi-file, so the intent classifier set `plan_first`, and the session waited
   for a plan approval that no one could give. The plan gate's TTL is 600 s, so
   the eval's 8-minute budget expired first. That is an unattended-run bug, not
   a model failure. `HarnessOptions.auto_approve_plan` now records the approval
   and continues; the remote daemon sets it (it has no approval surface) and the
   eval sets it, with `harness_approve_plan` as a polling fallback.
2. **`event_emitter` completed at the 25-turn grace but its hidden tests
   failed.** The model wrote a module that does not parse (`return ran;` outside
   a block) and still set `done:true`; its own summary admitted the file was
   broken. The done gate only ran cargo/tsc, and this repo has neither.
   `verification_gate_failures` now also runs `node --check` on the changed
   `.js/.mjs/.cjs` files, so the model gets a syntax error back instead of
   acceptance.

Both fixes landed after this run. Re-run the two tasks with
`EVAL_ONLY=multifile_refactor,event_emitter` before comparing pass rates with the
22 November baseline.

### The subset re-run exposed a third defect

`EVAL_ONLY=multifile_refactor,event_emitter` (report:
`docs/eval/loop-eval-hard-2026-11-25-subset.json`) passed `event_emitter`
(11 turns) but failed `multifile_refactor` in **2 turns**. The session ended
"completed" with no files changed: the provider returned two tool-call objects
concatenated into the text (`{...tool_call...}{...name...}`) with
`finish_reason=stop`. The compat layer's single-object parser rejected the
concatenation, saw no tool calls, and accepted the text as a final answer.

Fixed in `llm/compat.rs`:

- **Stream-parses every top-level JSON object** in the text and recovers
  `tool_call`, `tool_calls` and bare `{id, name, arguments}` objects, deduped.
- **Never finishes on an unrecoverable tool envelope**: text that starts with
  `{` and contains `"tool_call"` but yields no call keeps `done=false`, so the
  run continues instead of silently completing.
- `parse_haru_format` now also requires an empty tool-call list before accepting
  `done:true`, matching the other provider paths.

Tests: concatenated calls (2 recovered), truncated envelope (not done), and a
Haru envelope with `done:true` plus a pending call (not done).

`multifile_refactor` still needs a re-run after this parser fix; the
`event_emitter` result already shows the `node --check` gate working.

### Verification after the fixes: both tasks pass

`EVAL_ONLY=multifile_refactor,event_emitter` again on a build containing the
parser, plan-approval and syntax-gate fixes
(`docs/eval/loop-eval-hard-2026-11-25-subset2.json`):

| Task | Result | Turns | Tools | Tokens | Time |
|---|---|---|---:|---:|---:|
| multifile_refactor | ✅ pass | 6 | 8 | 68,784 | 179 s |
| event_emitter | ✅ pass | 21 | 20 | 341,864 | 518 s |

Effective result on the same 22 tasks: **22/22** — 20 measured in the full run,
and the two failures re-run green after the fixes. The fixes are harness-level
(plan approval, parser, syntax gate), not task-specific prompts.

## Deferred tool schemas (later 25 November run)

The model-facing request now carries the core tools plus `tool_search`; browser,
web, graph, dependency and DAG schemas load on demand. Same provider/model as the
re-run above, so this comparison is controlled.

| Task | Pass | Turns (before → after) | Tokens (before → after) |
|---|---|---|---|
| Fix a one-line bug | ✅ | 7 → 7 | 77,848 → 64,859 |
| Implement a feature | ✅ | 9 → 6 | 103,989 → 54,833 |
| Explain, no edits | ✅ | 2 → 2 | 21,153 → 17,119 |

**3/3 pass; total tokens 202,990 → 136,811 (−32.6%).** One small sample, but the
direction is the intended one: fewer schema tokens per request and no extra turns.

Hard-suite spot check (`EVAL_ONLY`):

- `vanta_discovery` **passed** using `tool_search` → `graph_search` /
  `memory_graph` (the deferred-load path worked end to end).
- `delegation_split` **passed** (`delegate`/`delegate_task` stay static).
- `memory_write` then `memory_recall` **2/2 passed**; recall run alone reports
  `MISSING`, which is correct because no earlier session wrote the value.

Reports: `docs/eval/loop-eval-2026-11-25-toolsearch.json`,
`docs/eval/loop-eval-hard-2026-11-25-toolsearch.json`,
`docs/eval/loop-eval-hard-2026-11-25-toolsearch-memory.json`.

### Full hard-22 re-run with deferred schemas

**22/22 effective.** The continuous run completed 19 tasks green; `csv_parser`
hit a transient 0-turn provider timeout and `delegation_split` / `git_commit`
were cut off when the evaluation host's 50-minute dev-shell timeout closed the
app mid-run. All three passed on a fresh app:
`csv_parser` 21 turns / 293,734 tokens, `delegation_split` 8 / 83,617,
`git_commit` 6 / 55,414.

Combined: **170 turns / 1.90M tokens**, versus **189 / 2.67M** for the same
provider before deferred schemas — **−10% turns, −29% tokens**, with the same
22/22 correctness. Reports:
`docs/eval/loop-eval-hard-2026-11-25-toolsearch-full.json`,
`docs/eval/loop-eval-hard-2026-11-25-toolsearch-missing.json`.

Everything else passed, including concurrency, both Rust tasks, cross-session
memory, Vanta discovery, delegation and git.

## Full hard-22, one uninterrupted run (conditional world tools)

Same provider/model. `world_board`/`world_status` are now offered only when
another session, pipeline, or Vanta agent is active in the project, and the
prompt no longer orders a board call before every write.

| Metric | 22 Nov baseline | 25 Nov pre-deferred | This run |
|---|---:|---:|---:|
| Pass | 22/22 | 20/22 + reruns | **22/22** |
| Turns | 251 | 189 | **160** |
| Tokens | 2.45M | 2.67M | **1.80M** |
| Median turns | 11 | 8 | **6.5** |
| `world_board` calls | 18 | 10 | **0** |
| Wall time | ~16 min | ~42 min | **20.3 min** |

This was one continuous session with no task reruns and no app restarts.
Report: `docs/eval/loop-eval-hard-2026-11-25-worldtools.json`.

The 3-task soft eval on the same build: 3/3, **6 / 4 / 2 turns**,
52,793 / 35,094 / 16,803 tokens (**104,690 total**) — 48.4% fewer tokens than
the original 202,990-token run. Report:
`docs/eval/loop-eval-2026-11-25-worldtools.json`.

## Browser tools re-run (25 November 2026)

After adding tabs and screenshots, the same hard-22 suite was re-run in one
uninterrupted session on the same build:

| Metric | This run |
|---|---:|
| Pass | **22/22** |
| Turns | 190 (median 6) |
| Tokens | 2.23M |
| Wall time | 21.9 min |
| `world_board` calls | 0 |
| browser tool calls | 0 (not needed by these tasks) |

The turn/token total is higher than the previous 160/1.80M run — per-task model
variance (thread counter 24 turns, CSV 18) — but still well below the 251/2.45M
baseline, with the same correctness. The concurrent suite also passed 11/11 on
this build, and the browser smoke passed 6/6 (tabs, PNG capture, switching,
closing). Reports:
`docs/eval/loop-eval-hard-2026-11-25-browser.json`,
`docs/eval/loop-eval-concurrent-2026-11-25.json`.

## Concurrent multi-project eval (25 November 2026)

`apps/desktop/scripts/loop-eval-concurrent.mjs` (`npm run test:loop:concurrent`) runs
against the real app. Three sessions start at once in three separate repos; one
dispatches a supervised `delegate_task` worker; a fourth session runs in an
isolated worktree and merges back. Report:
`docs/eval/loop-eval-concurrent-2026-11-25.json`.

| Assertion | Result |
|---|---|
| Three sessions overlap in time | ✅ 13.9 s of simultaneous execution |
| Project A and B tests pass; test files byte-identical | ✅ |
| Each repo changes only its own `app.py` (same file name) | ✅ `["M app.py"]` each |
| Supervised worker completes and writes `worker.txt` only in its project | ✅ `dispatch=completed`, `worker="supervised"` |
| World snapshot for A lists only A's sessions | ✅ |
| Worktree main checkout unchanged before merge | ✅ main `return 1`, worktree `return 2` |
| Worktree diff includes `app.py` | ✅ |
| Merge-back lands the change and cleans up | ✅ `merge=merged` |

All 11 assertions pass. The first run exposed a real delegation defect: the
supervised worker failed with **HTTP 401** because delegated workers resolved the
app's legacy default provider (a stale key) instead of inheriting the parent
session's provider/model. `HarnessSessionState` now records the resolved pair,
`delegate_task` passes it to the dispatch, and the synchronous `delegate` path
uses the same `provider_store::resolve_turn` resolver as the main loop. The rerun
passed every assertion.

## 1 December 2026 stress run (24-task suite)

**Provider/model:** OpenCode Go `deepseek-v4.1-flash`
**Reports:** `docs/eval/loop-eval-2026-12-01.json`,
`docs/eval/loop-eval-hard-2026-12-01.json`,
`docs/eval/loop-eval-hard-2026-12-01-subset.json`

### Soft suite

| Run | Score | Turns | Tools | Tokens | Time |
|---|---|---:|---:|---:|---:|
| 25 Nov slim baseline | 3/3 | 11 | 8 | 66,779 | 46 s |
| Before the run-shape fix | 3/3 | 9 | 10 | 81,884 | 59 s |
| After the run-shape fix | 3/3 | 10 | 7 | 91,128 | 52 s |

Correctness is unchanged. Turns are not worse than the 25 Nov build; the token
delta is consistent with the larger operating prompt (mode contract,
Vanta/LSP/Code Mode guidance) and per-run provider variance.

### Hard suite before the fixes

22/22 passed, but the cost regressed against the 25 Nov slim baseline:

| Metric | 25 Nov slim | This run | Delta |
|---|---:|---:|---:|
| Pass | 22/22 | 22/22 | - |
| Turns | 166 | 223 | **+34.3%** |
| Tokens | 1,389,440 | 2,661,515 | **+91.6%** |
| Wall time | 1,100 s | 1,625 s | **+47.7%** |

The cost was concentrated in a few tasks, all with the same signature: the model
called `haru.run`, read the result as an object, got `undefined` for
`.output`/`.exit_code`, and re-ran checks to "see" empty stdout. `ttl_lru_cache`
alone went from 4 turns / 27,911 tokens to **25 turns / 380,632 tokens**.

| Task | Baseline turns | This run | Tokens |
|---|---:|---:|---:|
| `ttl_lru_cache` | 4 | 25 | 380,632 |
| `merge_intervals` | 4 | 15 | 170,076 |
| `token_bucket` | 7 | 17 | 271,298 |
| `flatten_iterative` | 4 | 12 | 134,067 |
| `event_emitter` | 9 | 14 | 198,518 |

### Fixes

- **Code Mode run result is one explicit shape.** `haru.run` and
  `haru.run_command` now resolve `{ ok, exit_code, code, stdout, text, output }`
  instead of a raw text blob. The prompt states that exit 0 with no stdout is
  success, tells the model to read `.output`, and asks it to clean scratch files
  in the same step.
- **Tool items are deduplicated by `call_id`.** A turn payload carries both the
  call and result events, so Runs and the eval were counting (and displaying)
  every tool call twice. Projection keeps the result event, and reads collapse
  legacy duplicates without rewriting history.

### Post-fix subset (same model and tasks)

| Task | Before turns / tokens | After turns / tokens |
|---|---:|---:|
| `merge_intervals` | 15 / 170,076 | **7 / 76,078** |
| `ttl_lru_cache` | 25 / 380,632 | **7 / 87,102** |
| `token_bucket` | 17 / 271,298 | **7 / 82,919** |

The three-task total fell from **57 turns / 822,006 tokens / 387 s** to
**21 turns / 246,099 tokens / 200 s** (-63% turns, -70% tokens, -48% time) with
the same 3/3 result.

### Multi-request ordering and clarification

Two hidden tasks were added to the suite:

- `ordered_requests`: four requests in order, with an explicit "step 4 supersedes
  step 2; skip step 2". Pass in 5 turns; `req1/req3/req4` are correct and
  `req2.txt` was never created.
- `clarify_overlap`: steps 2 and 4 both write `beta.txt` with different content.
  Pass in 2 turns: the model asked one fenced `question` and wrote nothing.

The runner records `assistantMatch` for the question assertion, and `readOnly`
keeps the no-write guarantee. This is the regression test for the prompt rule
"an explicit skip wins; an ambiguous overlap asks before editing".

### Post-fix full suite

| Metric | 25 Nov slim | Post-fix full | Delta |
|---|---:|---:|---:|
| Original 22 tasks | 22/22 | 22/22 | - |
| Turns (22 common) | 166 | 174 | **+4.8%** |
| Tokens (22 common) | 1,389,440 | 1,974,963 | **+42.1%** |
| Wall time (22 common) | 1,100 s | 1,339 s | **+21.7%** |

The turn count is back within 5% of the baseline; the earlier run was +34%. All 22
original tasks still pass. The two new tasks were reported as FAIL for
test-harness reasons, not product failures: `delegation_split` required the
synchronous `delegate` while the model used supervised `delegate_task` (both are
delegation), and `clarify_overlap` put its question in `last_summary` a beat
after the final turn item was projected, so the assertion missed it. Both checks
are corrected in `loop-eval-hard.mjs`.

The remaining token cost is concentrated in two tasks: `toposort` (19 turns /
245k tokens) and `flatten_iterative` (12 / 128k). Both repeatedly tried a Windows
heredoc and then cleaned `__pycache__`; `rmdir` correctly asked for approval and
the retries were wasted. The prompt now says the Windows shell is `cmd.exe`
(no heredocs or multi-line commands), and to leave generated caches alone.

### Targeted rerun after shell guidance

Report: `docs/eval/loop-eval-hard-2026-12-01-targeted.json`

| Task | Before | After | Result |
|---|---:|---:|---|
| `flatten_iterative` | 12 turns / 127,917 | **9 / 96,028** | pass |
| `toposort` | 19 / 245,089 | **9 / 92,828** | pass |
| `delegation_split` | 8 / 79,610 | **6 / 62,751** | pass (`delegate_task`) |
| `clarify_overlap` | 3 / 26,377 | **2 / 18,212** | pass (question asked) |

4/4. The two Windows-shell tasks lost 10 turns and 152k tokens between them
once heredocs/multi-line commands and cache cleanup were ruled out, and the two
new tasks pass now that the delegation check accepts `delegate_task` and the
question assertion also reads the session summary.

## 4 December 2026 harness reliability pass

A broad read-only SimplyPDF summary ran 11 turns / 243,865 tokens / 661 s and
was aborted. The durable trace showed all 11 `code_mode` calls settled by 1:05;
the next provider request started at 1:05 and produced no durable turn
progress. A steer queued at 6:28 was still queued at the abort. Code Mode's
listing contract was confirmed as a retry source (`items.map is not a
function`, `SyntaxError`, `Bad control character`); the class of the final
provider wait was not recorded.

### Fixes

- **Code Mode** — `haru.list()` resolves to a real array with non-enumerable
  `total`/`returned`/`truncated`; oversized listings keep whole entries in a
  valid JSON envelope; `haru.run()` keeps its existing shape. Partial mutations
  survive a later script failure, take the normal pre-edit checkpoint, and are
  reported as `Partial`/`error` instead of optimistic `ok`.
- **Provider and steering** — SSE comments no longer extend the idle deadline;
  response headers and stalled error bodies are bounded; backoff and compaction
  are abortable without truncating history; steers return a `queued` /
  `undelivered` receipt and emit delivered/undelivered events. A steer that
  arrives before the first semantic token preempts the request. Legacy
  `steer_queue` rows still open and are discarded, never replayed.
- **Guidance** — the stable prompt is followed by one replaceable phase section
  (investigate / prepare-edit / edit / verify). Explicit read-only instructions
  override edit cues; combined investigate-and-fix starts evidence-first; a
  steer can update the phase without another model turn.
- **Skills** — builtins are embedded in the binary; discovery and loading use
  the same checkout under worktrees; workspace skills are trust-labelled and
  cannot silently replace builtins; the advertised index is capped at 6,000
  characters with `skill({ query })` for the full catalogue.
- **LSP** — the project watcher starts through the normal project flow and
  syncs on-disk agent edits/saves; cold-open `didOpen` is queued and replayed
  after a start or crash restart; document versions are strictly monotonic;
  sibling extensions share a server; private npm installs record every language
  the package serves with its own entry; TypeScript uses the installed
  package's Node engine floor; auto-install opt-out is enforced while manual
  installs still work; Settings resolves managed/private installs correctly.
- **Loop guards** — the repeat-error guard now blocks tweaked-argument retries
  too; diagnostic freshness compares against the last issued sequence, not the
  next one.

### Verification (native desktop, OpenCode Go `deepseek-v4.1-flash`)

| Check | Result |
|---|---|
| Steer during a keepalive-only stream | delivered in 0.28 s; stream cancelled; run completed |
| Code Mode write then throw | pre-edit checkpoint held the user's dirty `hello.txt`; path recorded; tool status `error` |
| Worktree skill | checkout skill advertised and loaded; project-root-only skill absent |
| Phase progression | investigate-first → edit → verify across four requests; stable prefix byte-identical |
| TypeScript diagnostics | editor open/change and on-disk watcher writes produced `ts(2322)` → clean → `ts(2322)`; auto-install disabled still used the installed server |
| Code Mode 800-file fixture | 43.4 s / 154,811 tokens / 8 turns / 6 calls → **23.3 s / 63,678 / 5 turns / 4 calls**; correct off-by-one diagnosis |
| Bug-quality fixture (4 planted bugs) | 33.8 s / 21,892 / 2 turns → **30.3 s / 21,741 / 2 turns**; **4/4 found both runs**, read-only; skill index 37,154 → 5,840 chars |

Frontend: **222 files / 3,008 tests** pass. Backend lib (Linux, Rust 1.95):
**1,864 passed, 4 failed** — the remaining failures are unrelated dirty-tree
features (browser inline tab IDs, web-search ranking, daily-time parsing, and
the static-schema budget). The Windows lib-test executable still fails before
Rust runs with `STATUS_ENTRYPOINT_NOT_FOUND`, so execution is on Linux.
`cargo check`, `tsc --noEmit`, ESLint, and the release build pass.

Limits: a clean-profile external npm/Node download was not exercised; installer
coverage is unit tests plus the existing managed 5.9.3 install. `haru.run` shell
edits remain outside the file-edit checkpoint (parity with `run_command`), and
live metrics are single runs, so turn-to-turn variance remains.
