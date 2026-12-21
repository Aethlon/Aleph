# HARU CLI

`haru` is agentic coding in the terminal. It is **not a second agent loop**
and it does **not embed the harness in-process**: it drives a backend over
HTTP + SSE — the desktop's full harness (tools, Vanta context, memory,
worktrees, thread history) by default, a remote `haru-server` when
configured, or a local `haru-server` **subprocess** it spawns itself when
neither answers. The target "serverless" model — `haru` running the kernel
in-process against the desktop's project DB, and a declared-agent
`haru headless` daemon — is planned, not implemented; see
[`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md) for the honest status table.

```
┌──────────────┐   ~/.haru/daemon.json    ┌────────────────────────────┐
│  haru (CLI)  │ ───────────────────────► │  HARU desktop (loopback)   │
│              │   bearer token, SSE      │  real harness + Vanta      │
│              │                          └────────────────────────────┘
│              │   [remote] url + token   ┌────────────────────────────┐
│              │ ───────────────────────► │  haru-server (remote host)  │
│              │   HTTP + SSE             │  PR / bug / edit tasks     │
│              │                          └────────────────────────────┘
│              │   spawns if desktop +    ┌────────────────────────────┐
└──────────────┘ ───────────────────────► │  haru-server (subprocess,  │
        │                                 │  loopback, killed on exit) │
        │                                 └────────────────────────────┘
        └── ~/.haru/cli.toml: provider, model, defaults, telemetry, update
```

One config, two fronts: `haru connect` writes the global config, the desktop
imports the provider into its encrypted store on the next launch, and both read
the same `~/.haru/cli.toml`.

## Install (so plain `haru` works)

```powershell
pwsh scripts/install-cli.ps1
# open a new terminal
haru
```

This copies `haru-cli.exe` to `%LOCALAPPDATA%\HARU\bin`, writes `haru.cmd`, and
adds that directory to the user PATH. The release bundle does the same by shipping
`haru-cli.exe` + `haru.cmd`; put both on PATH.

## Quick start (Windows checkout)

```powershell
.\haru.cmd                     # interactive agent window (full-window TUI)
.\haru.cmd --demo              # try the window offline: scripted run, no daemon
.\haru.cmd connect             # choose a provider and paste a key
.\haru.cmd "add a health endpoint and run the tests"
.\haru.cmd doctor              # why isn't it running?
```

From PowerShell without the shim:

```powershell
pwsh scripts/haru.ps1
```

From the Rust workspace:

```powershell
cargo run -p haru-cli --bin haru-cli -- chat      # interactive window
cargo run -p haru-cli --bin haru-cli -- --demo    # offline demo
cargo run -p haru-cli --bin haru-cli -- "prompt"   # one-shot
```

The binary is `target/debug/haru-cli.exe` (or `release`). It is named
`haru-cli` because the desktop already owns `haru.exe` in the Cargo target dir;
the shim exposes it as `haru`. The release bundle ships `haru.cmd` next to
`haru-cli.exe`.

On Linux/macOS:

```bash
./haru
```

## First run

1. `haru connect`
   - pick a provider (OpenCode Go, DeepSeek, OpenAI, Anthropic, OpenRouter,
     Google, custom)
   - pick or type a model
   - paste the key (hidden)
   - one small provider call verifies the key/endpoint/model; a failure is a
     warning, not a lost config
2. `haru`
   - starts the desktop if it is not running (it hosts the full harness)
   - opens the agent window: header (`project · model · state · elapsed`),
     streaming Markdown answer, compact one-line tool traces, plan/approval
     cards, a multiline prompt with slash completion, and a key hint bar
3. `/help` lists commands; `/exit` quits.

`haru --demo` opens the same window against a scripted stream, so the whole UI
can be tried without a daemon or a provider key.

## Interactive window (TUI)

The window is built on **ratatui** (pure Rust, crossterm backend; the stack
decision and why OpenTUI's Rust binding is not used are in the crate's
`src/tui/mod.rs`). It needs a real terminal on both ends:

- stdin **and** stdout are a terminal, and `TERM` is not `dumb`.
- `--plain` (or `HARU_NO_TUI=1`) forces the old line editor instead.
- Piped input is still one run (`echo "hi" | haru`), and piped output stays
  plain: no cursor control, no alternate screen, no escape sequences.
- `--json` output is unchanged by the TUI (JSON lines, one object per line).

### Keybindings

| Key | Action |
|---|---|
| `enter` | send · complete the highlighted menu item first |
| `shift+enter`, `alt+enter`, `ctrl+j` | newline (multiline prompt) |
| `tab` / `shift+tab` | complete a `/command` or a `/dir <path>` · cycle |
| `↑` / `↓` | completion menu, prompt lines, or history |
| `←` / `→`, `ctrl+←` / `ctrl+→` | move by char / word |
| `home` / `end`, `ctrl+a` / `ctrl+e` | line start / end |
| `ctrl+u` / `ctrl+k` / `ctrl+w` | kill to start / to end / previous word |
| `ctrl+r` | search prompt history |
| `pageup` / `pagedown` | scroll the transcript (follow mode resumes at the bottom) |
| `ctrl+c` | stop the run · clear the prompt · press twice at an empty prompt to exit |
| `ctrl+d` | quit (empty prompt) |
| `ctrl+o`, `f1`, `?` (empty prompt) | help overlay |
| `esc` | close the menu / dismiss a question / clear the prompt |
| `ctrl+l` | clear the transcript |

While a run is active the prompt still works: `enter` queues the next prompt,
and the spinner only animates while waiting. A dropped stream shows
`retrying in Ns (attempt N)` with a countdown.

### Slash commands in the window

`/help` · `/new` · `/dir <path>` · `/model <id>` · `/status` · `/search [text]` ·
`/answer [text]` · `/clear` · `/exit`

`/answer` with no text asks the daemon for a pending question and draws its
card; the next prompt (or `/answer <text>`) is sent as the answer.

### Demo mode

```powershell
haru --demo           # full TUI, scripted stream
haru --demo --plain   # replay the script as plain text (works in a pipe)
```

The demo plays as soon as the window opens: it streams Markdown, a code block, a
diff, tool traces, a retry countdown, a plan card, an approval card and a
question, then leaves the question open. Answer it with an option number
(`1` + Enter, or `/answer 1`) or your own words; type any prompt afterwards to
replay the script. `--demo --plain` prints the same script without the window.

### Testing the window

```powershell
cargo test -p haru-cli        # includes TUI snapshots, key handling, history,
                             # completion, resize, non-TTY matrix and the
                             # streaming/draw benchmarks (run with
                             # --nocapture to see the measured numbers)
```

Snapshot tests render into an in-memory terminal (`ratatui::TestBackend`) at a
fixed size and compare ANSI-stripped text, so they need no PTY.

If the desktop cannot be started, `haru doctor` prints the exact missing piece.

## Config

`~/.haru/cli.toml` (`%USERPROFILE%\.haru\cli.toml` on Windows) is the shared
provider/defaults profile. It is deliberately separate from the desktop's own
`~/.haru/config.toml` (theme, markers, legacy keys): the CLI must never rewrite
the app's settings, and the desktop only reads `cli.toml` to import the provider.

```toml
version = 1

[provider]
id = "opencode-go"
model = "deepseek-v4.1-flash"
endpoint = "https://opencode.ai/zen/go/v1"
api_key = "..."          # imported into the desktop encrypted store
api_key_env = ""         # optional; wins over api_key when set

[defaults]
dir = ""                 # default project; current directory when empty
mode = ""

[daemon]
auto_start = true        # desktop starts the loopback control server

[remote]
url = ""                 # https://your-agent.example.com
token = ""               # same value as HARU_API_TOKEN

[update]
feed = ""                # latest.json URL; empty disables updates
check = true

[telemetry]
remote = false           # opt-in only
endpoint = ""
token = ""
last_sync_ms = 0
```

`~/.haru/daemon.json` is written by the desktop on launch:

```json
{ "base_url": "http://127.0.0.1:4318", "token": "haru_remote_...", "version": "0.1.0" }
```

It is user-scoped, never served over the network, and the token is revoked and
re-issued whenever the desktop starts a fresh daemon. Revoke it in
Settings → Remote (label `haru-cli`).

Environment overrides: `HARU_HOME`, `HARU_DESKTOP`, `HARU_SERVER_URL`,
`HARU_SERVER_TOKEN`, `HARU_SERVER_BIN` (path to the sibling `haru-server`
binary used by the spawned/standalone fallbacks), `HARU_STANDALONE=1`
(force the one-shot `haru-server run` path), `HARU_UPDATE_FEED`,
`HARU_TELEMETRY_DB`.

## Commands

This table mirrors the `HELP` text in `crates/haru-cli/src/main.rs`; if the
two disagree, the binary wins.

| Command | What it does |
|---|---|
| `haru` | interactive agent window (TUI); a prompt piped on stdin is one run |
| `haru --demo` | interactive window on a scripted stream, no daemon, no key |
| `haru "prompt"` / `haru run "prompt"` | one-shot run on the connected backend |
| `haru chat [prompt]` | explicit chat (`chat` alone opens the window) |
| `haru resume <thread> [prompt]` | continue a thread (same history as the desktop rail) |
| `haru pr "goal" [--apply]` | PR task: desktop daemon if up, else standalone runner |
| `haru pr --standalone "goal"` | one ephemeral PR task via `haru-server run` subprocess, no daemon |
| `haru task --kind bug\|edit\|pr "goal"` | headless task on a remote `haru-server`, or `--standalone` |
| `haru threads [--json]` / `haru thread <id> [--json]` | list / open threads on the desktop daemon |
| `haru status [--json]` | daemon or server status (version, runs, queue) |
| `haru runs [--json]` | list sessions/runs on the daemon |
| `haru tasks [--json]` | list headless-server tasks |
| `haru task-artifact <id>` / `haru task-diff <id>` | print a headless task's Markdown report / unified diff |
| `haru queue [--dir <path>] [--cancel <id>] [--json]` | project run queue; cancel one entry |
| `haru steer <session> <msg>` | steer a running session (delivered at its next turn) |
| `haru approve <session> [id]` / `haru deny <session> [id]` | resolve a tool approval or the plan gate (desktop daemon) |
| `haru answer <session> [text]` | show or answer a pending question |
| `haru reject-plan <session>` | reject a waiting plan |
| `haru skills [--json]` | skills available to the project |
| `haru cancel <session>` | abort a running session |
| `haru memory [query] [--limit N] [--json]` | search shared (approved) memory on the daemon |
| `haru connect` | connect a provider/model (writes global config) |
| `haru login [--no-browser] [--url <dashboard>]` | sign in to your Aleph account via a web link (device flow) |
| `haru whoami [--json]` | signed-in account (CLI login or the desktop's) and where the provider comes from |
| `haru logout` | sign out of the CLI account (revoke the device in the dashboard too) |
| `haru background start\|stop\|status\|logs` | detached task runner (`haru-server serve`) that outlives the CLI and desktop |
| `haru doctor [--json]` | config, daemon, remote, telemetry, update feed |
| `haru update [--check] [--json]` | verify/download a CLI update |
| `haru telemetry status` | local DB, recording flag, remote opt-in state |
| `haru telemetry summary --days 7` | runs, verification, corrections, tokens, tool health |
| `haru telemetry remote enable --url https://...` | opt in to remote sync (prints exactly what is sent) |
| `haru telemetry remote disable` | opt out and clear the endpoint |
| `haru telemetry sync [--dry-run]` | send rows since the last sync |

Options: `--dir`, `--worktree`, `--model`, `--provider`, `--thread`, `--server`,
`--token`, `--remote`, `--local`, `--standalone`, `--once`, `--kind`, `--apply`,
`--plain`, `--demo`, `--json`, `--days`, `--dry-run`, `--verify`, `--repo-url`,
`--ref`, `--artifact-out`, `--diff-out`, `--limit`, `--cancel`.

There is no `haru cli` or `haru headless` subcommand today — those names are
the target model in [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md) §2. The
standalone binary is `haru-server` (`serve` / `run` / `runner`), not a `haru`
subcommand.

## Backends

Backend selection (`client::connect()` in `crates/haru-cli/src/client.rs`),
in order: forced remote (`--remote`) -> a configured/explicit remote that
answers and accepts the token -> the desktop daemon from
`~/.haru/daemon.json` -> a configured desktop URL -> a running detached
background worker (`haru background start`) -> auto-launched desktop binary
(30 s wait) -> configured remote again -> the detached background worker
(started on demand from the provider in `~/.haru/cli.toml`). An explicitly
named `--server` that is unreachable or rejects the token is an error, never a
silent fallback to another backend.

**Desktop (default, full harness).** The CLI reads `~/.haru/daemon.json`, checks
`/api/v1/status` with the token, and streams
`/api/v1/sessions/{id}/events`. Ctrl+C during a run calls
`POST /api/v1/runs/{id}/abort` and returns to the prompt. Threads are shared with
the desktop rail (`cli-<uuid>`), so a terminal follow-up and a desktop follow-up
are the same conversation. Approval/plan/question gates are answerable from
the terminal (`haru approve`, `deny`, `answer`, `reject-plan`); each gate
accepts exactly one answer.

**Remote (`haru-server`, headless).** Set `[remote] url`/`token`, pass
`--server/--token`, or export `HARU_SERVER_URL`/`HARU_SERVER_TOKEN`. `--remote`
forces it. The server runs its own standalone task loop (read/patch/search/run
when writable, checkpoints, verification) with the provider from its own env.
It is the deployment path for PR/bug agents and does not need the desktop.
Its API is `/v1/*` with a static `HARU_API_TOKEN` bearer — a different token
model from the desktop daemon's pairing tokens (see
[`REMOTE_MODE.md`](REMOTE_MODE.md) and [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md)).

**Detached background worker (fallback, survives exit).** When no desktop
and no configured remote answers, the CLI uses `haru background`: a
`haru-server serve` daemon started detached from the terminal (its own process
group on Windows, its own process group on Unix), recorded in
`~/.haru/background.json`, and reused by every later CLI invocation. The
worker keeps running when the CLI exits and when the desktop is closed, so a
run keeps going in the background. Data goes to `~/.haru/background/data` +
`~/.haru/background/out` (log: `~/.haru/background/server.log`) -- a separate
store from the desktop DB, so these runs are not desktop threads. Only
OpenAI-compatible endpoints work here; Anthropic is rejected explicitly.
`haru background status` / `stop` / `logs` manage it. In the interactive
window **Ctrl+D during a run detaches**: the window closes, the backend keeps
executing the session (`haru runs`, `haru resume <thread>`).
Use `--standalone`/`--once` (or `HARU_STANDALONE=1`) to skip any daemon
entirely for one `pr`/`task` prompt: the CLI runs `haru-server run` as a
child process (`--kind`, `--apply`, `--verify`, `--repo-url`, `--ref`,
`--artifact-out`, `--diff-out`, `--json`) and writes the Markdown report and
diff to the requested paths. `pr` stays read-only in both paths.

The renderer is shared: all backends normalize into text deltas, tool
start/end, verification, step and finish events. The in-process target (CLI
running the kernel itself, same project DB as the desktop) is **not**
implemented — see §Limitations and [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md).

## Account (shared with the desktop)

`haru login` signs the CLI in to your Aleph account with a **web sign-in
link** (a device flow over the dashboard's device-link API):

1. The CLI generates a one-time code (`XXXX-XXXX`) and a random claim secret,
   registers a `client: "cli"` link request at `POST /api/devices/link/start`,
   and opens `https://aleph.aethlon.xyz/link?code=...` in your browser
   (`--no-browser` prints the URL only; `--url` targets a local dashboard).
2. You sign in and press **Approve & sign in**; the CLI polls
   `/api/devices/link/status` with the claim secret until approved.
3. The approved device credential is stored under `[account]` in
   `~/.haru/cli.toml` (`token`, `user_id`, `email`, `device_id`,
   `device_auth_id`, `relay_*`). The CLI authenticates to the dashboard with
   `Authorization: Bearer <token>` and `x-aleph-device-id` (`GET /api/cli/me`,
   `/api/sync/*`). Nothing prints or logs the claim secret or the token.

**Sign in once, everywhere.** The desktop and the CLI share the same account:

- Signed in on the **desktop** -> `haru whoami`, `haru doctor` and the TUI
  welcome card read `GET /api/v1/account` from the desktop daemon and show
  `signed in as <email> · Aleph desktop`; no CLI login is needed.
- Signed in from the **CLI** (`haru login`, or `/login` inside the TUI window)
  -> the credential belongs to the same Aleph account; the device shows under
  Devices in the dashboard and can be revoked there (`haru logout` clears the
  local credential).

**Providers and models stay in sync in both directions:**

- `haru connect` (or `/model` in the TUI) writes `~/.haru/cli.toml` and then
  calls the running desktop's `POST /api/v1/providers/import-cli`, so the
  desktop uses the new provider/model immediately (no restart).
- Every desktop provider change (`provider_set`, `provider_set_model`,
  `provider_save_config`, `provider_clear`) mirrors the provider back into
  `~/.haru/cli.toml`, so the CLI always sees the same provider/model/key.
  An existing desktop key still wins on startup import.

`haru whoami` prints the account (source `cli`, `desktop` or `none`) and the
provider/model with its source (`cli.toml` or `Aleph desktop`). `--json` gives
one object for scripting.

## Background tasks

`haru background start` launches the detached task runner (see Backends
above). Runs submitted to it keep going after the CLI or the desktop exits,
and are picked up again by the next CLI invocation. `haru background status
[--json]`, `haru background stop`, `haru background logs [lines]` manage it.
In the interactive window, Ctrl+C stops a run; Ctrl+D **detaches** and leaves
it running.

## Run the headless agent on a server

`haru-server` is a single static binary with no Tauri, webview or Node
dependency. Build and run it on any Linux host (or container) that has `git`
and TLS CA certificates:

```bash
cargo build --release -p haru-server
HARU_API_TOKEN=<token> HARU_ALLOWED_DIRS=/data/project \
  ./target/release/haru-server serve
```

Point the CLI at it with `--server https://your-host --token <token>`.
Full reference (provider env vars, auth, limits, the always-on requirement):
[`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md).

## Telemetry

Local recording is on by default and covers **the agentic loop and Vanta only**:
run outcomes, turns, tool calls, tokens, verification, error classes and Vanta
index counts. No prompts, messages, file contents, paths, tool arguments or tool
output are stored. IDs are salted hashes; see `docs/TELEMETRY.md`.

Remote sync is **opt-in and visible**:

```powershell
haru telemetry remote enable --url https://your-agent.example.com/v1/telemetry --token <token>
haru telemetry sync --dry-run
```

`haru-server` exposes an authenticated append-only sink at `POST /v1/telemetry`
(NDJSON under `$HARU_DATA_DIR/telemetry/`). Nothing is sent until `remote enable`
and every send is reported in the terminal. There is no silent upload.

## Updates

`haru update --check` reads `[update] feed`, a JSON document:

```json
{
  "version": "0.2.0",
  "url": "https://example.com/haru-cli-0.2.0.exe",
  "sha256": "<64 hex>",
  "notes": "what changed"
}
```

`haru update` downloads, verifies SHA-256, and stages the binary next to the
running one. The next launch swaps it in before parsing arguments and re-executes
with the same args. With no feed configured the command says so; nothing is
downloaded from an implicit channel.

## Security notes

- The loopback daemon binds `127.0.0.1` only. The CLI token is a normal pairing
  token (hashed at rest in the desktop DB, raw only in the user-scoped
  `~/.haru/daemon.json`).
- `~/.haru/cli.toml` stores the provider key in plaintext for this release.
  It is written owner-only on Unix; on Windows it inherits the user profile ACL.
  `api_key_env` avoids the file entirely. The desktop keeps its own encrypted
  copy once imported.
- `--key` on the command line is visible in the process list; prefer the hidden
  prompt or `api_key_env` in scripts.
- `haru connect` never overwrites an existing desktop key: the import is
  skipped when the provider already has a credential.

## Limitations (v1)

- The full harness requires the desktop daemon; the CLI auto-starts the
  desktop when it can find the binary, and otherwise falls back to a remote
  or spawned `haru-server` subprocess (separate loop, separate data dir,
  OpenAI-compatible endpoints only). The CLI does **not** yet embed the
  harness in-process — that extraction is in progress (see
  [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md) §4).
- The remote/spawned server has no thread continuity, no Vanta graph, no
  approval gates and no steer; each prompt is a standalone task. Gates are
  desktop-daemon-only, where `haru approve`/`deny`/`answer`/`reject-plan`
  answer them from the terminal (one answer per gate; duplicates get `409`).
- There is no `haru headless` declared-agent daemon yet: no `haru headless`
  command, no wired agent-declaration config, and no webhook/cron trigger
  routes on `haru-server`. Headless
  work starts only via an authenticated `POST /v1/tasks|orchestrations`, a
  `haru-server run` one-shot, or the external origin queue in `runner` mode.
- The interactive window needs a terminal. Piped runs, `--json`, and
  `--plain` keep the line-oriented output, and the window never emits escape
  sequences into a pipe.
- The CLI update feed and the telemetry receiver are deployment concerns; the
  mechanisms ship, the endpoints are yours.
