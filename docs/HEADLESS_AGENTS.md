# Headless agents and the serverless direction

HARU has three ways to run an agent today — the desktop app, the `haru`
terminal CLI, and the standalone `haru-server` — and one target direction,
referred to here as **Haru serverless**: the CLI runs the harness itself
locally, and a headless daemon runs declared, trigger-driven agents on a
server. This document states plainly what exists today, what is still being
extracted, and what is only planned. Nothing in the "Planned" column has code
behind it yet; do not configure a deployment around it.

| Surface | Today | Target |
|---|---|---|
| Desktop app | Full harness in the Tauri app; owns sessions, Vanta, memory, worktrees | Unchanged |
| `haru` (CLI) | Front-end to a backend over HTTP + SSE (desktop daemon, remote `haru-server`, or a spawned local `haru-server` subprocess) | `haru` / `haru cli` runs the agentic harness **in-process**, sharing the desktop's project DB |
| `haru-server serve` | Long-lived HTTP + SSE daemon with its own limited task loop (`pr`/`bug`/`edit`) and fixed-roster orchestrations | `haru headless`: long-lived multi-agent daemon with **declared** agents, providers, triggers, work dirs and budgets |
| `haru-server run` | One ephemeral task, then exit (CI/containers) | Unchanged |

## 1. Current truth

### 1.1 `haru-cli` does not embed the harness

The terminal binary (`crates/haru-cli`, shipped as `haru-cli.exe` with a
`haru` shim) contains no agent loop. Every run goes over HTTP + SSE to one of
three backends, chosen by `client::connect()` in
`crates/haru-cli/src/client.rs`:

1. **Desktop daemon (default, full harness).** The CLI reads
   `~/.haru/daemon.json` (written by the desktop at launch), or auto-starts
   the desktop binary and waits for that file. Threads, Vanta context,
   memory, worktrees and approval gates are the desktop's. See
   [`REMOTE_MODE.md`](REMOTE_MODE.md) for the `/api/v1/*` surface.
2. **Remote `haru-server`.** `[remote] url`/`token` in `~/.haru/cli.toml`,
   `--server`/`--token`, `--remote`, or `HARU_SERVER_URL`/`HARU_SERVER_TOKEN`.
   The server runs its own task loop; there is no thread continuity and no
   Vanta graph (each prompt is a standalone task).
3. **Spawned local `haru-server` subprocess (fallback).** When neither the
   desktop nor a configured remote answers and a provider is connected
   (`haru connect`), the CLI spawns the sibling `haru-server` binary on a
   loopback port (`Remote::spawn_local`), drives it over the same
   `/v1/tasks` API, and kills it when the CLI exits. This is a subprocess,
   **not** in-process embedding: the spawned server has its own loop, its own
   limited tool set, and a separate data directory
   (`~/.haru/server/data` + `~/.haru/server/out`, log at
   `~/.haru/server/server.log`), never the desktop session DB. It also only
   speaks the OpenAI chat protocol — `spawn_local` rejects Anthropic and
   requires an OpenAI-compatible endpoint
   (opencode-go, deepseek, openai, openrouter, custom).

The one-shot variant of (3) is `--standalone`/`--once` (or `HARU_STANDALONE=1`):
for `pr`/`task` prompts the CLI runs `haru-server run` directly as a child
process and streams/checks its artifact and diff files
(`run_standalone_once` in `crates/haru-cli/src/client.rs`). If no
`haru-server` binary sits next to `haru-cli`, both fallbacks fail with that
exact instruction (run `scripts/install-cli.ps1`, or
`cargo build -p haru-server`; `HARU_SERVER_BIN` overrides the search).

Commands that exist today are the ones in the `HELP` text in
`crates/haru-cli/src/main.rs` — interactive window, one-shot, `chat`,
`resume`, `pr`, `task`, `threads`/`thread`/`status`/`runs`/`tasks`,
`task-artifact`, `task-diff`, `queue`, `steer`, `approve`, `deny`,
`answer`, `reject-plan`, `skills`, `cancel`, `memory`, `connect`,
`doctor`, `update`, `telemetry …`, `--demo`, `--server`, `--remote`,
`--local`, `--standalone`, `--once`, `--kind`, `--apply`, `--json`, etc.
Full reference: [`CLI.md`](CLI.md). There is **no** `haru cli` or
`haru headless` subcommand today; those names below refer to the target only.

### 1.2 `haru-server` today: a real but limited standalone loop

`crates/haru-server` is a standalone Rust binary (no Tauri/WebView/Xvfb) with
three modes (`crates/haru-server/src/standalone.rs`):

- `haru-server serve` (default, also the zero-arg form when `HARU_API_TOKEN`
  is set) — the long-lived authenticated HTTP + SSE daemon.
- `haru-server run …` — one ephemeral task, no listener, no
  `HARU_API_TOKEN`; exits with the task's exit code. Supports `--repo-url`
  clone + `--ref`, `--apply`, `--verify`, `--artifact-out`, `--diff-out`,
  `--json`.
- `haru-server runner --url <origin> --token <vor_…> [--once]` — polls an
  external vanta-origin coordinator's runner queue and executes claimed jobs.
  The origin service itself is not in this repository; only this polling
  worker is.

The `serve` loop is `crates/haru-server/src/agent.rs` driving
`crates/haru-server/src/tools.rs` through `crates/haru-host` (`LocalHost`).
That is **not** the desktop harness: the tool set is `list_files`,
`read_file`, `grep`, `repo_map` (a bounded symbol list, not the Vanta graph),
`search_web`, `web_fetch`, `git_status`, `git_diff`, plus `write_file`,
`apply_patch`, `run_command` and `checkpoint` only when the task is writable.
There are no approval/plan gates and no steer endpoint on this server.
Kinds are `pr` (always read-only — `apply` with `pr` is a `400` on the API
and the loop forces read-only), `bug` and `edit` (writable only with
`apply: true`). Serve defaults are 16 turns / 600 s per task
(`haru_runtime::DEFAULT_MAX_TURNS` / `DEFAULT_TIMEOUT_MS`); `run` mode
defaults to 40 turns unless `--max-turns` is given. The first write creates a
git checkpoint; `verify_command` runs after edits and a nonzero exit fails
the task.

Beyond tasks, `serve` exposes (router in `build_router`,
`crates/haru-server/src/main.rs`): `GET /health`, `GET /readyz`,
`GET /v1/models`, `POST|DELETE /v1/admin/models[/:id]`, `GET /v1/usage`,
`POST /v1/chat/completions` (OpenAI-compatible proxy over the model catalog),
`GET /v1/agents` (the fixed twelve-agent roster from `haru-orchestrator`),
`GET|PUT /v1/profile`, `POST /v1/plans`, `POST|GET /v1/orchestrations`,
`GET /v1/orchestrations/:id`, `POST /v1/orchestrations/:id/cancel`,
`POST|GET /v1/tasks`, `GET /v1/tasks/:id`, `POST /v1/tasks/:id/cancel`,
`GET /v1/tasks/:id/events` (SSE with `Last-Event-ID` replay; a `resync`
event when the client's id was evicted), `GET /v1/tasks/:id/artifact`,
`GET /v1/tasks/:id/diff`, and `POST /v1/telemetry` (opt-in sink). Manual
`POST` calls are the only way to start work today — there are no webhook or
cron triggers and no declared-agent config file in this codebase.

### 1.3 Data stores are per-backend, never shared silently

| Backend | Store | Notes |
|---|---|---|
| Desktop daemon | Desktop project DB (per-project SQLite under the app data dir) | Threads are shared between the ADE/IDE rail and `haru resume` (`cli-<uuid>` threads) |
| Spawned local `haru-server` | `~/.haru/server/data` (`HARU_DATA_DIR`), `~/.haru/server/out` | Separate from the desktop DB; tasks do not appear as desktop threads |
| Remote `haru-server serve` | Server-local `HARU_DATA_DIR` (e.g. the `/data` volume): `tasks.json` snapshot, `models.json`, encrypted `model_keys.json`, `profile.json`, `telemetry/*.jsonl`; artifacts in `HARU_OUT_DIR` | In-flight tasks at restart become `failed` ("interrupted by server restart"); **orchestrations are in-memory only** and are lost on restart |

## 2. Target: the Haru serverless model (planned)

These are design targets, recorded so the current code can grow toward them.
None of them is implemented yet.

### 2.1 `haru` / `haru cli` — in-process local harness

The CLI should run its own agentic harness locally: the same in-process
kernel and tools as the desktop, against the **same project DB**, so a
terminal run and a desktop run are the same thread, memory and Vanta state
with no daemon in between. Today the closest mechanisms are the desktop
daemon (full harness, other process) and the spawned `haru-server`
subprocess (other loop, other store). Getting to in-process means finishing
the ARK extraction in [`ARK_ARCHITECTURE.md`](ARK_ARCHITECTURE.md): one
kernel (`crates/haru-agent`, target), tools behind the `crates/haru-host`
boundary, and storage behind `crates/haru-storage` — the host boundary
already exists (`HaruHost` in `crates/haru-host`, `LocalHost` in
`crates/haru-server/src/host.rs`, `TauriHost` in
`apps/desktop/src-tauri/src/host.rs`), but only the checkpoint, file
read/write/run and `vanta` context arms use it so far.

### 2.2 `haru headless` — declared multi-agent daemon

The target headless mode is a long-lived, highly configurable daemon (the
shape is comparable to dusk.bot): agents, providers, **triggers**
(webhook, cron, manual), work directories and budgets are **declared** in
configuration, and clients (CLI, desktop, scripts) connect over the
authenticated HTTP/SSE API. `haru-server serve` + env vars + manual
`POST /v1/tasks|orchestrations` is the nearest thing today, but:

- there is no `haru headless` command and no agent-declaration config file
  or parser wired into the server — today's configuration surface is
  environment variables, an optional model-catalog JSON, the runtime
  model-admin API, and `profile.json`;
- no webhook or cron trigger routes are wired into the `serve` router
  (verified against `build_router` in `crates/haru-server/src/main.rs`);
  work starts only on an explicit authenticated request, or via the
  external origin queue in `runner` mode;
- budgets today are per-request (`max_turns`, `timeout_ms`) plus the
  server-wide production ceilings in `crates/haru-server/src/production.rs`,
  not per-agent declared budgets;
- the agent roster behind `POST /v1/orchestrations` is fixed in code
  (`haru-orchestrator`), not declared by the operator.

Illustrative target shape only — **no such file or parser exists**:

```toml
# ILLUSTRATIVE TARGET SHAPE ONLY — not implemented, do not deploy against this.
[[agents]]
name = "pr-reviewer"
kind = "pr"
provider = "opencode-go"          # or a catalog id
model = "deepseek-v4.1-flash"
workdir = "/data/project"         # confined by HARU_ALLOWED_DIRS
budget = { max_turns = 16, timeout_s = 600, max_concurrent = 2 }

[[agents.triggers]]
type = "webhook"                  # planned; needs its own auth/secret
path = "/hooks/pr-reviewer"

[[agents.triggers]]
type = "cron"                     # planned; needs an always-on machine
schedule = "0 9 * * 1-5"
# manual = authenticated POST /v1/tasks …  (the only trigger that exists today)
```

## 3. Headless deployment today (`haru-server serve`)

This section describes the deployable server that exists now. The target
`haru headless` daemon in §2.2 would keep this API/auth/storage shape and add
declaration + triggers on top; until that code lands, deploy `serve` (or the
ephemeral `run` mode) and start work with authenticated requests.

### 3.1 Provider configuration (environment, server-side only)

| Variable | Meaning |
|---|---|
| `HARU_PROVIDER_ENDPOINT` | OpenAI-compatible base URL (e.g. `https://opencode.ai/zen/go/v1`, `https://api.openai.com/v1`) |
| `HARU_PROVIDER_KEY` | Provider API key. `OPENAI_API_KEY` is also accepted. Never taken from clients; stripped from child-command environments |
| `HARU_PROVIDER_MODEL` | Default model (code default `gpt-4o-mini` when neither env nor catalog sets one); a task's `model` field overrides per request |
| `HARU_MODEL_CATALOG_JSON` | Optional full catalog (`haru-gateway`): per-model endpoint, `api_key_env`, tier, capabilities. Replaces the single-provider vars |
| `HARU_SEARCH_ENDPOINT` | Optional search gateway enabling the `search_web` tool |
| `HARU_ENCRYPTION_KEY` | Optional 64-hex key encrypting runtime-registered model keys in `<data>/model_keys.json`; otherwise a generated `<data>/encryption_key` file is used — back up `/data` or set this before registering keys |

Runtime model registration (`POST /v1/admin/models`, `DELETE
/v1/admin/models/:id`) persists metadata to `<data>/models.json` and stores a
supplied `api_key` encrypted; keys are never returned by any route. The
standalone loop speaks the OpenAI chat protocol, so Anthropic-native
endpoints are not usable through it today.

### 3.2 Auth, bind, and limits

- `HARU_API_TOKEN` (≥ 16 characters) is **mandatory** for `serve`. Startup
  fails fast without it; the only exception is `HARU_ALLOW_DEV_NO_AUTH=1`
  together with a loopback bind, for local development only
  (`crates/haru-server/src/production.rs`). Comparison is constant-time.
  `HARU_ADMIN_TOKEN` optionally gives `/v1/admin/*` its own credential
  (otherwise the admin routes accept `HARU_API_TOKEN`).
- Every route except `GET /health` and `GET /readyz` requires
  `Authorization: Bearer <token>`. SSE clients may use `?token=` **only** on
  `/events` routes; ordinary routes reject query tokens.
- Bind from `HARU_BIND_ADDR` + `HARU_PORT` (defaults `0.0.0.0:8080`;
  invalid values are startup errors, never silent fallbacks). Do not expose
  the listener publicly: reach the machine through your own authenticated
  tunnel.
- Production ceilings are env-tunable and fail-fast when malformed:
  `HARU_MAX_CONCURRENT_TASKS` (8), `HARU_MAX_STORED_TASKS` (100),
  `HARU_TASK_RETENTION_SECS` (86400), `HARU_RATE_LIMIT_PER_MIN` (120),
  `HARU_MAX_ACTIVE_ORCHESTRATIONS` (4), body/artifact/diff/event caps,
  request and provider timeouts — all in
  `crates/haru-server/src/production.rs`.
- `HARU_ALLOWED_DIRS` confines task `dir` values to canonical roots
  (production must set it, e.g. `/data/project`; unset preserves the legacy
  "any existing directory" behaviour with a startup warning). The bearer
  token therefore grants read/write (and, for writable tasks, command
  execution) inside those roots — treat it like an SSH key.

### 3.3 Running on a server and the always-on requirement

`haru-server` is a single static binary with no Tauri, webview or Node
dependency. Build and run it on any Linux host or container that has `git`
and TLS CA certificates:

```bash
cargo build --release -p haru-server
HARU_API_TOKEN=<token> HARU_ALLOWED_DIRS=/data/project \
  ./target/release/haru-server serve
```

- **Data:** point `HARU_DATA_DIR` (task snapshot), `HARU_OUT_DIR` (artifacts)
  and `HARU_ALLOWED_DIRS` (project roots) at server-local directories. Data
  stays server-local: it is not the desktop session DB, tasks do not show up
  in desktop threads, and wiping the data directory destroys the record —
  pull artifacts/diffs first.
- **Always-on:** keep one long-lived instance because SSE clients expect a
  live listener. For one-off work use `haru-server run`, which needs no
  listener and exits when the task ends.
## 4. Implemented / in progress / planned

| Capability | Status | Where |
|---|---|---|
| `haru` → desktop daemon (full harness, threads, gates) | Implemented | `crates/haru-cli/src/client.rs` (`Desktop`, `connect`); `apps/desktop/src-tauri/src/network/daemon.rs`; [`REMOTE_MODE.md`](REMOTE_MODE.md) |
| `haru` → remote `haru-server` (`--server`/`--remote`, tasks + SSE) | Implemented | `crates/haru-cli/src/client.rs` (`Remote`); `crates/haru-server/src/main.rs` (`build_router`) |
| Spawned local `haru-server` subprocess fallback (loopback, killed on CLI exit) | Implemented | `crates/haru-cli/src/client.rs` (`Remote::spawn_local`) |
| `haru --standalone`/`--once` one-shot via `haru-server run` subprocess | Implemented | `crates/haru-cli/src/main.rs`; `client::run_standalone_once`; `crates/haru-server/src/standalone.rs` |
| `haru-server serve`: `pr`/`bug`/`edit` tasks, SSE replay, cancel, artifact/diff, checkpoints, `verify_command` | Implemented | `crates/haru-server/src/main.rs`, `agent.rs`, `tools.rs`, `checkpoint.rs` |
| `haru-server serve`: model catalog + admin registration, usage, chat-completions proxy, profile, telemetry sink | Implemented | `crates/haru-server/src/main.rs`, `models.rs`, `profile.rs`, `provider.rs`, `production.rs` |
| `haru-server serve`: `POST /v1/plans` + orchestrations over the fixed roster | Implemented (in-memory state; lost on restart) | `crates/haru-server/src/orchestration.rs`; `crates/haru-orchestrator` |
| `haru-server runner` polling an external origin queue (`--once` ephemeral) | Implemented (origin service not in this repo) | `crates/haru-server/src/standalone.rs` (`run_runner_mode`) |
| Headless server binary (`serve`, `run`, `runner`) | Implemented | `crates/haru-server` |
| `HaruHost` boundary shared by server (`LocalHost`) and desktop (`TauriHost`) | In progress — checkpoint + file read/write/run + `vanta` context routed; patch/LSP/MCP/search/approvals and Vanta graph/memory still desktop-only | `crates/haru-host`; `crates/haru-server/src/host.rs`; `apps/desktop/src-tauri/src/host.rs`; [`ARK_ARCHITECTURE.md`](ARK_ARCHITECTURE.md) |
| `haru`/`haru cli` in-process harness sharing the desktop project DB | In progress — this is the standalone extraction; today the CLI bridges over HTTP or spawns `haru-server` | `crates/haru-cli/src/client.rs`; ARK phases in [`ARK_ARCHITECTURE.md`](ARK_ARCHITECTURE.md) |
| Orchestration persistence across restart | Planned (tasks persist via `tasks.json`; orchestrations do not) | `crates/haru-server/src/main.rs` (`persist_state`) |
| `haru headless` declared-agent daemon (declared agents/providers/work dirs/budgets) | Planned — no command, config file or parser exists | — (target in §2.2) |
| Webhook + cron triggers | Planned — no trigger routes wired into the `serve` router today; manual authenticated POSTs and the external origin queue are the only ways work starts | — (target: `crates/haru-server`) |
| Per-agent declared budgets | Planned — only per-request `max_turns`/`timeout_ms` + server-wide ceilings exist | `crates/haru-server/src/production.rs` |

## See also

- [`CLI.md`](CLI.md) — `haru` commands, config (`~/.haru/cli.toml`,
  `~/.haru/daemon.json`), backends and security notes.
- [`REMOTE_MODE.md`](REMOTE_MODE.md) — the desktop loopback daemon
  (`/api/v1/*`), pairing tokens, `/remote` PWA. Different API from
  `haru-server`'s `/v1/*`; do not mix the two token models.
- [`ARK_ARCHITECTURE.md`](ARK_ARCHITECTURE.md) — kernel/host extraction that
  the in-process CLI depends on.
- [`PR_BUG_AGENTS.md`](PR_BUG_AGENTS.md) — the `pr`/`bug` specialist
  procedures the server kinds mirror.
