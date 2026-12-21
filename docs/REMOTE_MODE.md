# Remote mode

HARU's remote mode is one authenticated HTTP + SSE server on the machine where
the code lives. The desktop app, a browser on another device and a script all
talk to the same control plane; work does not move to the client.

> **Scope:** this document covers the **desktop loopback daemon** only —
> `http://127.0.0.1:4318` (Settings → Remote, or auto-started for the CLI),
> `/api/v1/*` routes, pairing tokens stored as SHA-256 digests in the desktop
> DB. It is a different API from the standalone headless server:
> `haru-server serve` exposes `/v1/*` on `HARU_BIND_ADDR:HARU_PORT`
> (default `0.0.0.0:8080`) behind a static `HARU_API_TOKEN`, with its own
> server-local data dir and no desktop threads. Do not mix the two token
> models or route tables. See [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md) for
> the headless/serverless direction and which pieces exist today.

```
HARU desktop (agent window)  ──┐
browser at /remote           ──┼── http://127.0.0.1:4318 ── Rust harness, git, worktrees
script with a pairing token  ──┘
```

The listener is **loopback-only**. Reaching it from a phone or another machine
is the user's own tunnel (Tailscale, SSH port-forward, reverse proxy), followed
by a pairing created in **Settings → Remote**. Nothing is exposed publicly by
this feature.

## Pairing

1. Start the server in **Settings → Remote**.
2. Create a pairing and give it a device name.
3. Copy the token or link shown once. Settings → Remote also renders a QR
   **locally** from that same URL and token; no QR service is called. Only the
   token's SHA-256 digest is stored in `remote_clients`; revoking it makes every
   later request return `401`.
4. Open `http://127.0.0.1:4318/remote/` (or the tunneled URL) and paste the
   token. A loopback link is local-only; reaching it from a phone needs the
   local-network toggle or the user's own tunnel. No access is exposed
   automatically.

`/health`, `/remote/`, its manifest, service worker and icon are public; every
`/api/v1/*` route requires a token.

## Terminal CLI bridge

With `[daemon] auto_start = true` in `~/.haru/cli.toml` (the default), the
desktop starts this loopback server at launch, issues a pairing labelled
`haru-cli`, and writes `~/.haru/daemon.json` (base URL + raw token, user-scoped,
never served). The `haru` terminal command reads that file and drives the same
harness: `POST /api/v1/runs`, `GET /api/v1/sessions/:id/events`,
`POST /api/v1/runs/:id/abort`. Rotating the token is just deleting the file and
restarting the app; the previous pairing is revoked. `auto_start = false` keeps
the server manual-only (Settings → Remote).

Backend selection in the CLI (`client::connect()`,
`crates/haru-cli/src/client.rs`) is: forced remote (`--remote`) → a
configured/explicit remote `haru-server` that answers and accepts its token →
this desktop daemon → auto-launched desktop → configured remote → a spawned
local `haru-server` **subprocess** on loopback (separate data dir under
`~/.haru/server/`, killed when the CLI exits; OpenAI-compatible endpoints
only). `haru pr/task --standalone` bypasses this daemon entirely and runs
`haru-server run` as a one-shot child process. None of these fallbacks embeds
the desktop harness in the CLI process, and none of them shares the desktop
session DB — see [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md) §1.3. An explicit
`--server` that is down or rejects the token fails loudly instead of silently
falling back to this daemon.

Interactive gates are answerable from the terminal too, through the same
functions the desktop cards call:

```bash
haru approve <session> [id]       # approve a tool approval (or the plan gate)
haru deny <session> [id]          # deny a tool approval (or reject the plan)
haru answer <session> [1|2,3|text] # show or answer a pending question
haru reject-plan <session>       # reject a waiting plan
haru skills [--json]             # skills available to the project
```

Each gate accepts exactly one answer. A duplicate or stale answer returns
`409` (the approval entry is removed under the registry lock, the plan guard
clears `plan_pending`, and a question id is claimed once), and an answer after
abort or after the run settled is refused the same way. Approval resolution
re-emits `session.tool.approval_resolved`; a rejected plan produces
`session.plan.rejected`; an accepted question emits a `session.notice` with
`kind: "question_answered"` and the follow-up session id. All three events
travel on the session SSE stream, so a CLI attached to it can clear the card.

The per-id routes use axum 0.7 placeholders (`:id`); a `{id}` route is a literal
segment and returns 404.

## Mobile / PWA

The mobile client is the same authenticated console, installed as a PWA:

1. Open `/remote/` on the phone (through the user's tunnel).
2. Pair with a token from **Settings → Remote**.
3. Use the browser's **Install** / **Add to Home Screen** action. The manifest
   gives it a standalone window, HARU icon and dark theme; Android Chrome also
   exposes an in-app **Install** button.

The shell (`/remote/`, manifest, icon) is cached by `/remote/sw.js`; API calls
are always live and never cached. The console subscribes to
`/api/v1/events?token=…` for run/queue/supervision boundary events and keeps a
15-second poll as a fallback. On narrow screens a fixed bottom navigation
switches between Home, Runs, Queue and Supervise; the desktop layout shows all
sections at once.

Control events (tool, approval, phase, plan, finish/error, supervision) are also
written to the user-global `bus_events` outbox. A client that reconnects with
`Last-Event-ID` gets the durable tail plus the recent token-delta ring, so a
server restart no longer looks like a long gap. Deltas stay live-only and are
rebuilt from the thread projection on reload.

**Scope decision:** there is no separate native iOS/Android binary. The
installable PWA is the mobile client surface; adding a store app would duplicate
the same API and UI without improving parity.

## Authentication

```http
Authorization: Bearer haru_remote_<uuid>
```

`X-Haru-Token: <token>` is accepted too. SSE clients that cannot set headers may
use `?token=` **only** on `/events` routes (`/api/v1/events` and
`/api/v1/sessions/{id}/events`); ordinary routes reject query tokens so they
cannot leak into history.

## Endpoints

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/health` | Public liveness; version, DB, session count |
| `GET` | `/api/v1/status` | Version, thread/run/queue counts, server info |
| `GET` | `/api/v1/threads` | Sessions grouped by durable `thread_id` |
| `GET` | `/api/v1/runs` | Every live and persisted run |
| `POST` | `/api/v1/runs` | Start a run (`dir`, `prompt`, optional `thread_id`, `worktree`, `provider`, `model`, `fresh`) |
| `GET` | `/api/v1/runs/{id}` | One run (session id) |
| `POST` | `/api/v1/runs/{id}/abort` | Abort a run |
| `POST` | `/api/v1/runs/{id}/steer` | Queue a steering message (`{ "message": "..." }`) |
| `POST` | `/api/v1/runs/{id}/approve-plan` | Release a plan gate |
| `POST` | `/api/v1/runs/{id}/reject-plan` | Reject a waiting plan gate (the run stops) |
| `GET` | `/api/v1/runs/{id}/pending` | Pending tool approvals, the waiting plan, and terminal/aborted flags |
| `GET` | `/api/v1/runs/{id}/approvals` | Tool approvals waiting in the session, as the desktop card payloads |
| `POST` | `/api/v1/runs/{id}/approvals/{approval_id}` | `{ "approved": true\|false }`; accepted exactly once |
| `GET` | `/api/v1/runs/{id}/question` | The pending `question` card (404 when none) |
| `POST` | `/api/v1/runs/{id}/answer` | Answer it and start the follow-up run |
| `GET` | `/api/v1/skills?dir=` | Skills available to a project (project shadows global) |
| `GET` | `/api/v1/queue?dir=` | Durable pending prompts |
| `POST` | `/api/v1/queue/{id}/cancel` | Cancel a queued prompt |
| `GET` | `/api/v1/events` | SSE boundary stream for the console; `?token=` accepted |
| `GET` | `/api/v1/sessions/{id}/events` | SSE; `Last-Event-ID` replays the durable control outbox plus the recent delta ring, including across a server restart |
| `GET` | `/api/v1/supervision?project_dir=` | Tasks, dispatches, messages, gates |
| `POST` | `/api/v1/supervision/tasks` | Create a supervised task |
| `POST` | `/api/v1/supervision/tasks/{id}/dispatch` | Dispatch a worker |
| `POST` | `/api/v1/supervision/tasks/{id}/pause` | Pause at the next checkpoint |
| `POST` | `/api/v1/supervision/tasks/{id}/resume` | Resume from the checkpoint |
| `POST` | `/api/v1/supervision/tasks/{id}/gate` | Create a decision gate (pauses a running worker) |
| `POST` | `/api/v1/supervision/tasks/{id}/messages` | Send a message to a worker |
| `POST` | `/api/v1/supervision/gates/{id}/resolve` | `{ "approved": true|false, "note": "..." }` |
| `GET` | `/api/v1/memory/shared?query=&limit=` | Shared memory query |
| `POST` | `/api/v1/dictate` | Transcribe one short voice recording (`{ audio, format, sample_rate? }`) |
| `GET` | `/remote/` | Public installable console shell |
| `GET` | `/remote/manifest.webmanifest` | Public PWA manifest |
| `GET` | `/remote/sw.js` | Public offline-shell service worker |
| `GET` | `/remote/icon.svg` | Public HARU app icon |

Legacy `/api/v1/sessions` aliases for the run and gate endpoints remain for
scripts that predate the run vocabulary.

### Remote voice input

`POST /api/v1/dictate` takes one short recording from the console:

```json
{ "audio": "<base64>", "format": "webm|ogg|wav|mp4", "sample_rate": 16000 }
```

Bounds are 8 MB and 120 seconds. The console records with `MediaRecorder`,
decodes and resamples the take in the browser, and posts 16 kHz mono WAV; the
daemon links no audio codec, so compressed containers are refused with `415`
instead of being mis-decoded. The existing dictation engines do the work,
preferring the in-process built-in Parakeet engine: Hex is a desktop-local
service, so it is used only when it is the configured engine and is present.
Success is `200 { text, engine, duration_ms }`; `501` means no speech engine is
available on this machine, and the console then falls back to the browser's
own `SpeechRecognition` when it exists. The transcript is appended to the
composer and never sent automatically.

## Examples

```bash
TOKEN=haru_remote_...
BASE=http://127.0.0.1:4318

curl -s $BASE/api/v1/threads -H "Authorization: Bearer $TOKEN"
curl -s -X POST $BASE/api/v1/runs \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"dir":"C:/repo","prompt":"Fix the failing test","fresh":true}'
curl -s -X POST $BASE/api/v1/runs/<id>/abort -H "Authorization: Bearer $TOKEN"
curl -s $BASE/api/v1/supervision -H "Authorization: Bearer $TOKEN"
curl -s -X POST $BASE/api/v1/supervision/tasks/<id>/pause -H "Authorization: Bearer $TOKEN"
```

SSE from a browser:

```js
new EventSource(`${base}/api/v1/sessions/${id}/events?token=${token}`)
```

## Not this server: standalone `haru-server`

The routes above are the desktop daemon. The standalone headless binary
(`crates/haru-server`, `haru-server serve|run|runner`) serves a different,
smaller API — `/health`, `/readyz`, `/v1/tasks`, `/v1/orchestrations`,
`/v1/models`, `/v1/agents`, `/v1/plans`, `/v1/profile`, `/v1/usage`,
`/v1/chat/completions`, `/v1/telemetry` — behind `HARU_API_TOKEN` (≥ 16
characters, constant-time; `HARU_ADMIN_TOKEN` optionally splits admin
routes), with SSE `?token=` allowed only on `/events` routes. Its store is
server-local (`HARU_DATA_DIR`: `tasks.json` snapshot, artifacts in
`HARU_OUT_DIR`); it has no pairing table, no `/remote` console, no approval
gates and no desktop thread continuity. Deployment (always-on host, provider
env vars) and the target `haru headless` declared-agent
daemon are documented in [`HEADLESS_AGENTS.md`](HEADLESS_AGENTS.md); there is
no `haru headless` command or webhook/cron trigger implementation today.

## Operational notes

- Stopping the server ends live SSE streams and releases the port; a restart can
  bind immediately.
- A token grants local code execution through the harness. Treat it like an SSH
  key: one per device, revoke on loss.
- Pairings survive an app restart; revoked pairings stay listed for audit.
- The browser console is dependency-free and served from the Rust binary, so a
  paired device needs no build step or app install.
