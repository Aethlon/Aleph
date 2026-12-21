# Behaviour telemetry (agentic loop + Vanta)

HARU records **machine behaviour** so the harness can be improved from evidence
instead of anecdotes: how runs end, where tools fail, how often a correction was
needed, how many tokens a verified change costs, and whether Vanta indexing is
healthy.

**Scope is deliberately narrow: the agentic loop and Vanta.** The IDE, editor,
browser, git UI and chat content are not instrumented. This is not product
analytics and it does not leave the machine.

- Store: `%APPDATA%\com.aethlon.haru\telemetry.sqlite` (Windows),
  `~/Library/Application Support/com.aethlon.haru/telemetry.sqlite` (macOS),
  `$XDG_DATA_HOME/com.aethlon.haru/telemetry.sqlite` (Linux).
- Override for a terminal/session: `HARU_TELEMETRY_DB=/path/to/telemetry.sqlite`
  or `--db <path>`.
- Reports: `telemetry-out/` in the repo (`latest.md`, `latest.json`).

## CLI first

The CLI is the first surface. It opens the same file the app writes and works
while HARU is closed.

```powershell
cd apps/desktop/src-tauri
cargo run -p haru-telemetry -- summary --days 7
```

Build a standalone binary:

```powershell
cargo build --release -p haru-telemetry
# target/release/haru-telemetry.exe
```

Or install it on PATH:

```powershell
cargo install --path crates/haru-telemetry
```

Try it without waiting for a real run:

```powershell
haru-telemetry demo --db $env:TEMP\haru-demo.sqlite
haru-telemetry summary --db $env:TEMP\haru-demo.sqlite
haru-telemetry export --db $env:TEMP\haru-demo.sqlite --out telemetry-out
```

### Commands

| Command | What it answers |
|---|---|
| `summary` | Is the harness getting better? Completion, verification, corrections, tokens, tool health. |
| `runs` | Which individual runs failed or needed a correction, with turns/tools/tokens/duration. |
| `errors` | Which error classes dominate (timeout, auth, rate limit, build, tool). |
| `tools` | Which tools fail, how often, and how slow their p50/p95 is. |
| `tokens` | Token spend and verified runs per day. |
| `recent` | Raw event tail for debugging the recorder itself. |
| `export` | JSON + Markdown report into `telemetry-out/`. |
| `status` | Database path, enabled flag, event count, schema version. |
| `enable` / `disable` | Toggle future recording; existing rows are kept. |
| `clear --yes` | Delete every telemetry row. |

Options: `--days N`, `--limit N`, `--project PATH` (hashed before querying),
`--kind KIND`, `--json`.

## What is recorded

| Event | Fields | Notes |
|---|---|---|
| `run.start` | intent, mode, continuation, corrective flag, signal count, prompt length bucket, attachment count, max turns, provider, model | No prompt text. |
| `run.end` | outcome, duration, turns, tool calls, input/output/cached tokens, files-changed **count**, verify cycles/state, tool-failure count | One per run, including `interrupted` via `Drop`. |
| `tool.call` | tool name, status, duration, error class | `vanta` is recorded by op (`vanta.search`, `vanta.graph_notes`, ...). No arguments or output. |
| `verify` | passed/failed, failure count | From the programmatic gate (`cargo check` / `tsc --noEmit` / repo checks). No compiler text. |
| `model.error` | class (`auth`, `rate_limit`, `timeout`, `context`, `provider_5xx`, `parse`, `network`, `model_error`) | No message, no URL, no key. |
| `error.panic` | the fact that a panic happened | No message or source location (both can contain user content); best-effort because a panic may abort before the writer flushes. |
| `user.feedback` | `yes` / `no` | The chat check-in. Boolean + hashed thread/session only; no text. |
| `vanta.index` | files considered/indexed, symbols, edges, unresolved, skipped counts, duration | Counts only; no paths or symbols. |

### Outcomes

| Outcome | Meaning |
|---|---|
| `done` | Finished with no file edits. |
| `verified` | Finished after edits and the programmatic gate passed. |
| `unverified` | Finished after edits, but the gate never passed (skipped or exhausted its cycles). |
| `error` | Provider error, timeout, turn-budget exhaustion, or repeated no-progress stop. |
| `cancelled` | User abort or rejected plan. |
| `interrupted` | The process/run ended without settling (crash, forced stop). |

### Metrics that are heuristics

`Corrected` is not ground truth. A run is counted as corrected when the **next
prompt in the same thread** matches a weighted correction lexicon after the
thread already has history. Two signal points are required, so a bare "no"
does not count. Every surface labels it as a heuristic. The raw signal count is
stored in `run.start.detail` so the lexicon can be tuned without re-recording.

`Feedback` is the explicit check-in: the chat asks "Did HARU get the work done?"
after a completed run and records `yes` or `no` as `user.feedback`.
`Satisfaction` is `yes / (yes + no)`. It is a direct human signal, stored with
only the boolean and hashed ids - no question, answer text or conversation.
It complements, and does not replace, the `Corrected` heuristic.

## Privacy contract

Never written:

- prompt or message text;
- file contents, file paths, symbol names, repository names;
- tool arguments, tool output, command lines, URLs;
- API keys, tokens, headers, cookies, endpoint URLs;
- anything typed by the user.

Model and provider **names** are recorded so token spend can be attributed.
Endpoint URLs and credentials are not.

Identifiers (`project`, `thread`, `session`, `run`) are stored only as
`sha256(install_salt + id)` truncated to 16 hex chars. The salt is generated on
first open and lives in `telemetry_meta.install_salt` inside the telemetry
database. Deleting the database rotates the salt. Rows can be grouped within
one install but cannot be joined back to a conversation, a project path, or a
chat transcript.

`clear --yes` deletes every event. `disable` stops future writes without
deleting history. The app records from a bounded channel and drops events if
the writer cannot keep up: telemetry never backpressures a run.

## Architecture

```
agent loop ─┐
            ├─ TelemetryRun (app/src/telemetry.rs) ─┐
Vanta ingest┘                                      ├─ sync_channel(8192) ─ writer thread ─ telemetry.sqlite
                                                   │
CLI (haru-telemetry) ──────────────────────────────┘  reads the same file
```

- `crates/haru-telemetry/` — schema, `Store`, aggregates, prompt
  classification, error classification, CLI.
- `apps/desktop/src-tauri/src/telemetry.rs` — recorder thread, `TelemetryRun` guard, Vanta
  index hook, Tauri commands.
- `apps/desktop/src-tauri/src/agent/run_loop.rs` — run start/end, turn usage, tool calls,
  verification gate, provider errors.
- `apps/desktop/src-tauri/src/vanta/ingest.rs` — one `vanta.index` event per reindex pass.

### Tauri commands (for the dashboard that comes next)

`telemetry_status`, `telemetry_summary`, `telemetry_runs`, `telemetry_events`,
`telemetry_set_enabled`, `telemetry_clear`. These are read-only over the same
aggregates the CLI prints; the UI is intentionally not part of this first cut.

## Known gaps

- The dashboard is not built yet; the CLI is the supported surface.
- Sub-agent and DAG work is visible only as the tool call that started it
  (`delegate`, `delegate_task`, `swarm_dag_execute`), not as separate runs.
- Compaction, approvals and steering are not individual events yet.
- `Corrected` is a lexicon heuristic, not a human label.
- Only the programmatic gate is treated as verification; a manual "looks good"
  in chat does not mark a run verified.

These are additive: add a kind to the crate, emit it from the loop, and teach
`summary`/`export` to read it. The closed vocabulary is in
`crates/haru-telemetry/src/lib.rs`.
