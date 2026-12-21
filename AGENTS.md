# AGENTS.md — HARU repository guide

Read this before making changes. The UI style guide is mandatory for any
frontend work: **`docs/UI_STYLE_GUIDE.md`**.

## Repo map

| Path | What it is |
|---|---|
| `apps/desktop/` | HARU IDE UI — React 19 + Vite 7 + Tailwind v4 + Tauri v2 + Zustand + framer-motion |
| `apps/desktop/src-tauri/` | Rust Tauri app (agent harness, swarm sub-agents, LSP proxy, memory, indexer, git) |
| `crates/` | Reusable Rust crates (host boundary, protocol, runtime, orchestrator, gateway, VANTA, CLI/server) |
| `ref/opencode/` | Fresh reference checkout of `anomalyco/opencode` — protocol, browser plugin, provider connect flows |
| `ref/t3code/` | Fresh reference checkout of `pingdotgg/t3code` — preview automation, provider auth state machine, multi-surface UI |
| `docs/BROWSER_AGENT_REFERENCE.md` | How OpenCode/t3code browser automation works and how HARU's `browser_*` tools map to it |
| `docs/PROVIDER_LINKING_REFERENCE.md` | Provider account-linking designs from t3code/OpenCode and the proposed HARU layer |
| `docs/VANTA_WORLD.md` | How the Vanta world is wired for agents: agents, tasks, claims, board, persistence |
| `docs/UI_STYLE_GUIDE.md` | Canonical frontend design system |
| `docs/AGENT_RUNTIME_PLAN.md` | Owned Rust agent runtime: parts, coordinator, migration, acceptance tests |
| `docs/AGENT_WINDOW_FIRST_PLAN.md` | Agent window as the primary surface: control plane, providers, queue, worktrees, phases |
| `docs/ORCHESTRATION_COMPETITIVE_REPORT.md` | t3code/Orca/opencode orchestration analysis and feature gaps |
| `docs/OPENCODE_GO.md` | OpenCode Go account linking, API key flow, HARU provider integration |
| `docs/REMOTE_SERVERS.md` | SSH server profiles, encrypted credentials, host-key trust, browser QR link |
| `docs/DICTATION.md` | Whisper-Flow-style dictation plan: capture, local model, cloud fallback, UX |
| `docs/LOOP_EVALUATION.md` | Live native-loop benchmark: methodology, results, known efficiency gaps |
| `docs/TELEMETRY.md` | Agentic-loop + Vanta behaviour telemetry, privacy contract, `haru-telemetry` CLI |
| `docs/CLI.md` | `haru` terminal agent: shared config, desktop bridge, remote deployment |
| `docs/HARNESS_DEEP_DESIGN.md` | ACP, code mode, dynamic budgets, goal state, plan-first Vanta design |
| `docs/REMOTE_MODE.md` | Authenticated remote server, pairing tokens, HTTP/SSE API, `/remote` console |

## Frontend workflow

```powershell
cd apps/desktop
npm run dev        # Vite dev server (Tauri: npm run tauri dev)
npm run build      # tsc + vite build (always run before finishing)
npm run lint       # eslint src/
npm run test       # vitest
npm run test:loop  # live harness eval (needs the app running with WebView2 CDP)
npm run test:loop:hard # 22 hidden-test tasks incl. memory/Vanta/delegation/git
```

Verification required before finishing ANY frontend change:
1. `npx tsc --noEmit` — zero errors
2. `npm run lint` — zero errors (pre-existing `no-explicit-any` warnings are tolerated, do not add new ones)
3. `npm run test` — all green
4. `npm run build` — succeeds

## Backend workflow

```powershell
cargo check        # from the repo root; required after any .rs change (first build ~5 min)
```

## Release workflow

```powershell
pwsh scripts/build-release.ps1    # clean tree required; -AllowDirty for a local smoke build
pwsh scripts/verify-release.ps1   # hashes, manifest encoding, updater signatures
```

Artifacts land in `dist-release/`; the build script prints the publish steps.
The clean-VM checklist is `docs/RELEASE_SMOKE_TEST.md`.

Backend event namespaces (frontend depends on these — do not rename):
- `agent-stream:*` / `session.*` — harness turn engine (event_bus.rs re-broadcasts)
- `swarm.dag.*` + `agent-stream:sub_agent_progress`, `session.subagent.*` — sub-agent/DAG runs
- `world.session.*`, `world.dag.*` — harness world state deltas (`src/world.rs`)
- `lsp-*`, `indexing-*`, `diagnostics-updated`, `sys-metrics` — infra events

## Key architecture facts

- **No router.** Screen = `currentProject ? workspace : hub` in `AppShell.tsx`.
- **Sessions** are chat threads. NOTE: session tabs no longer exist in the
  titlebar (their CSS was removed as dead) — do not describe them as tabs.
  Open files live in the editor tab strip (`SlidePanelViewer.tsx` `TabBar`);
  view tabs (`view:<id>`) ride that same strip.
- **Editor = Monaco** (`components/editor/MonacoEditor.tsx`,
  `lib/editor/monacoSetup.ts`). Workers are shimmed in
  `lib/editor/workers/*.worker.ts` (monaco's exports map blocks deep imports —
  do not import `monaco-editor/esm/...` directly). LSP providers wrap the Rust
  proxy (`lib/lsp/lspClient.ts`). Chat code blocks still use lezer
  (`components/chat-code-lezer.ts`).
- **Sub-agents vs Crew rooms (locked rule).** `delegate` / `delegate_task`
  create ephemeral sub-agents for internal one-off work inside the current
  session; use them by default unless the user explicitly asks for a Crew,
  named/persistent agents, or a shared room. `crew_create` creates persistent
  Crew profiles; `crew_room_create` creates a shared room containing the user
  and its listed member agents only. Members read each other's messages in that
  room transcript only and talk with `crew_room_post` + `@Name` mentions; never
  wake non-members and never use `crew_message_send` DMs for a team task.
  Orchestrator-created room members are temporary by default: completing the
  room removes those profiles while transcripts/tasks/artifacts stay stored
  (`keep_members: true` keeps them; `crew_delete` removes a member manually).
  The same rules live in the system prompt (`apps/desktop/src-tauri/src/agent/prompt.rs`)
  and `docs/CREW_ROOMS_AND_SUBAGENTS.md`. UI: rooms live inside the Crew screen
  (no dedicated Rooms nav tab); clicking an agent or a room opens its chat there.
- **Agents are observers, not managers.** Harness (Rust) owns lifecycle;
  agents see own-project awareness only (system prompt block + read-only
  `world_status` / `world_board` + `vanta({op:"world"})`). Vanta world tasks are
  opened by `RunGuard::track_task` for sessions and sub-agents and settled on
  every exit path, so the board shows what each run is actually doing. Frontend
  mirrors truth in `agentRunStore` (runs/DAGs) and `vantaStore`.
- **Vanta knowledge is agent-facing.** `vanta_memory` is the code-aware,
  encrypted memory store (scopes, provenance, file/symbol links, lexical recall,
  soft retraction); `vanta_note` is the commit-able note layer (DB authority,
  `.vanta/notes/*.md` export, file-hash staleness, conflict copies,
  markdown→DB sync). The Vanta inspector's Knowledge tab lists both. The simple
  key/value path remains `save_memory_item` / `memory_search`; do not merge the
  two stores.
- **Remote servers are profiles plus encrypted credentials.** `remote_servers.rs`
  owns host/user/auth metadata, host-key pinning and SSH exec through `russh`;
  the password/key lives in `remote_credentials` encrypted with the app key and
  is never returned to the model. The agent tool is `remote` (deferred); missing
  credentials publish `remote.credential_required` and the agent window opens the
  same docked card used for questions. Browser access is a separate pairing-token
  QR link (`docs/REMOTE_SERVERS.md`).
- **Provider account linking is a typed flow.** `apps/desktop/src-tauri/src/provider_auth.rs`
  is the pure contract/state machine; `provider_auth_service.rs` owns the
  process registry, Tauri commands, and the OpenCode device + OpenCode Go
  API-key drivers; `apps/desktop/src/components/settings/ProviderAccountCard.tsx`
  is the shared card for both. Do not put tokens or device codes in state or
  errors.
- **Foreground commands yield to a steer.** `run_command` runs through the
  same tracked shell-job transport as `background:true`, but as a quiet job
  whose result is returned inline. If a steer arrives while it is running, the
  job is promoted to background, the tool returns immediately with its job id
  and log path, and the run loop drains the new message.
- **The agent loop is owned in Rust — no ACP, no external runtime.**
  opencode is a reference for loop semantics, not a dependency. The target
  runtime (parts, coordinator, runner, typed outcomes) and its phased
  migration are in `docs/AGENT_RUNTIME_PLAN.md`; the Orbit UI contract is
  `https://research.aethlon.xyz/agent.html`.
- **The host boundary is `crates/haru-host`.** `HaruHost` owns the
  workspace, data dir, read/write access, events, git checkpoint, cancellation,
  optional Vanta context, the approval gate, and the file read/write/run tool
  primitives. `haru-server` implements it as `LocalHost`; the desktop implements
  it as `TauriHost` (`apps/desktop/src-tauri/src/host.rs`). The desktop pre-edit checkpoint,
  `write_to_file`/`view_file`/`view_file_range`/`batch_read`/`run_command` and
  the approval gate already go through it. The remaining arms (patch, LSP, MCP,
  search) are migrated incrementally, not all at once.
- **The agent window is the only window opened at startup; the IDE is a
  separate `main` window created on demand.** `agent.html` hosts only the ADE
  (`src/agent-window/boot.tsx` → `SurfaceHost` → `AgentWorkspace`) and
  `index.html` hosts only the IDE (`src/main.tsx` → `AppShell`). `main` is
  declared with `create: false` in
  `apps/desktop/src-tauri/tauri.conf.json`, and nothing in the ADE boot creates
  it. The window switch (`components/WindowSwitch.tsx`) focuses or launches the
  other window through `lib/windowAgent.ts` (`openMainWindow` /
  `openAgentWindow`); each window is its own webview, so IDE tabs, terminal PTYs
  and unsaved buffers stay in the IDE while the ADE keeps its thread, draft and
  run. A project handoff rides `PENDING_OPEN_PROJECT_KEY` +
  `haru-xw:open-project` and only fills an empty IDE hub (`ifEmpty`). The
  control-plane model, phases and acceptance tests are in
  `docs/AGENT_WINDOW_FIRST_PLAN.md`.
- **No lazy chunk may import an HTML entry.** `main-*.js` calls
  `createRoot(#root)`; `agent.html` mounts `#agent-root`, so a chunk that pulls
  the IDE entry throws React #299 inside the ADE. Rollup otherwise hoists
  modules shared by the IDE entry and a lazy Settings tab into the entry chunk.
  Keep that shared set narrow in `apps/desktop/vite.config.ts`
  (`haru-settings-shared`, `vendor-icons`, `vendor-motion`); do not group whole
  directories, or Monaco/CodeMirror leak into the ADE boot.
  `scripts/check-haru-chunk-graph.mjs` fails `npm run build` on a regression.
- **The terminal CLI drives the same harness, not a second loop.**
  `crates/haru-cli` reads `~/.haru/daemon.json` (written by
  `apps/desktop/src-tauri/src/cli_bridge.rs`) and streams the desktop's authenticated loopback
  API. `~/.haru/cli.toml` (`crates/haru-config`) is shared with the
  desktop, which imports the CLI provider into its encrypted store on startup.
  A headless `haru-server` deployment is the remote/PR-agent path.
- **Worktree isolation is per thread.** `HarnessOptions.dir` is the project
  root; `worktree` is the checkout tools write to. Mappings live in
  `harness_thread_worktrees`; `harness_worktree_create/get/list/remove` own
  them. Never point DB/memory/queue keys at a worktree path.
- **Review is worktree-scoped.** `harness_thread_diff` and
  `harness_thread_diff_file` diff from the stored base SHA and include
  untracked files; `harness_review_checks` runs the repo checks in that
  checkout. Review notes are main-side artifacts sent as the next prompt.
  `harness_worktree_merge_back` merges/rebases into base, reports conflicts,
  and only cleans up on success; `harness_worktree_continue_merge` finishes the
  merge/rebase after conflicts are resolved and staged;
  `harness_worktree_abort_merge` aborts a conflicted merge/rebase without
  deleting the branch or worktree.
  `git_post_pr_review_comments` publishes local notes to the open PR/MR
  (inline first, general note fallback) and returns per-note status.
  `harness_thread_pr_body` builds the PR description from the complete thread
  diff (all files, no 300-file review cap), commit list and dirty-tree state;
- **Per-thread checkpoints are git trees, not stash entries.** A checkpoint is a
  commit built from the working tree through a throwaway `GIT_INDEX_FILE`, then
  pinned at `refs/haru/checkpoints/<id>`; HEAD, the branch and the user's index
  are never touched. Restore rewrites tracked + untracked non-ignored files,
  removes files created after the checkpoint, and first saves a "Before
  restoring" checkpoint so the restore is undoable. Ignored files are untouched.
  Commands live in `agent/checkpoints.rs`; UI is the Checkpoints review tab plus
  the bookmark action in the thread header.
- **Design mode is a real preview window, not a sandboxed iframe.** A dedicated
  Tauri webview (`design-preview`) loads a loopback dev-server URL and receives
  an initialization script that outlines hovered elements and stores the last
  click as selector + computed styles + markup. The agent window polls that
  payload and shows copy actions in Review → Design. The preview has no
  capability entry and non-loopback URLs are refused. It must pass the same
  `additionalBrowserArgs` as the configured windows: Windows WebView2 rejects a
  second environment with different options on the shared user-data folder
  (`ERROR_INVALID_STATE`) and leaves a registered but dead webview. Do not
  replace it with an iframe: the app CSP applies to `srcdoc`/local-scheme
  frames and would block the page's JS and the picker.
- **Remote/server mode is one authenticated loopback server.** `network/daemon.rs`
  serves the REST + SSE API and `/remote` console; `network/remote.rs` owns
  pairing tokens (shown once, stored as SHA-256 digests) and thread grouping.
  Every data route requires `Authorization: Bearer` (or `?token=` for SSE);
  `/health` and `/remote` are public. Ports, queue cancel and supervision
  pause/resume/gate actions are exposed. The console is an installable PWA
  (`/remote/` + manifest + service worker) with a bottom nav on phones and a
  live `/api/v1/events` SSE stream; the API stays live while only the shell is
  cached. Do not bind beyond 127.0.0.1; remote access is the user's tunnel.
- **Supervision maps Task → Dispatch → Message/Gate onto the swarm runner.**
  `delegate_task` creates a task and background dispatch; `worker_done` carries
  `task_id` + `dispatch_id`. Gates block dispatch and pause a running worker at
  the next checkpoint; approving resumes it, denying cancels it. The board is
  `supervision.rs`; the UI is the Supervisor tab in the agent window. Keep
  `delegate` (synchronous) and `delegate_task` (supervised) distinct.
- **Thread continuity is implemented by grouping, not by reusing a session.**
  Follow-ups still start a fresh-context session (the native loop's model), but
  every run carries `thread_id`, the rail groups by it, and the thread view
  loads all sessions in that thread. `harness_runs` / `harness_turn_items` are
  the durable projection of the flat sessions (backfilled from `session.meta`
  and `chat.turn`); the UI is Review → Runs (`review/RunsPanel.tsx`).
  `AppThread → Run → TurnItem` is the target vocabulary; do not reintroduce
  one-rail-row-per-session.
- **The workspace panel is thread-independent and persisted.** Its chrome
  (open, tab strip, active tab, recently closed) lives in `agentStore` and is
  mirrored into `agent-window/prefs.ts` (`workspacePanelOpen/Tabs/Active/
  RecentClosed`, v4), so a thread switch, a panel close and a restart keep the
  strip; `closeWorkspacePanel()` hides the pane without clearing tabs and
  `openWorkspacePanel()` with no argument reopens the tab that was active.
  Closing the last tab is the only thing that empties the strip. Tab bodies stay
  mounted and inactive ones are `hidden` (keep-alive), while tab-local selection
  (file target, Canvas mode/component) is cached per checkout root in
  `right/panelMemory.ts` — in memory only, so a dead worktree path cannot
  return after a restart. Do not mount a tab body while the panel is closed:
  `ConversationView` gates `RightPanel` on `panelOpen` plus a 220 ms close
  window so a persisted Browser tab cannot boot an iframe at launch.
- **External harnesses are out of scope.** HARU uses **model providers only** (OpenAI, Anthropic, Google, DeepSeek, OpenCode Go, custom endpoints). Claude Code, Codex, OpenCode CLI, Cursor, Grok and ACP are competitive context, not executors. OpenCode Go is a model provider (API key), not OAuth and not a harness. See `docs/ORCHESTRATION_COMPETITIVE_REPORT.md` and `docs/OPENCODE_GO.md`.
- **Orbit console** = `components/agents/AgentPanel.tsx`, opened as center tab
  `view:agents` via `openViewTab('agents', 'Agents')`.
- **Backend sub-agent APIs:** `swarm_run_sub_agent` (single run),
  `swarm_dag_define/execute/status/list/cancel` (pipeline DAGs).
- **LSP install constraints (do not regress):**
  - `typescript-language-server` drives a TypeScript **5.x** compiler. Pin
    `typescript@5.9.3`; the 7.x npm package no longer ships `lib/tsserver.js`.
  - Inject `initializationOptions.tsserver.path` for TS/JS starts (workspace
    copy first, HARU's private install second).
  - Taplo's npm package (`@taplo/cli`) is the formatter only. TOML needs the
    standalone `taplo` binary and runs it as `taplo lsp stdio`.
  - Version probes use the flag each tool accepts: `go version`,
    `gopls version`, `java -version`, everything else `--version`.
- Zustand stores: `store/index.ts` (persisted app+terminal+ui slices),
  `sessionStore`, `haruStore` (projects), `agentRunStore`.
- **Naming:** everything is `Haru`/`haru:`/`haru-*` (events, storage keys,
  classes, types) — never introduce `nori` names. Only exception: the legacy
  billing URL in `lib/billing.ts`.

## Conventions

- Icons: `@phosphor-icons/react` only (use the `components/PhosphorIcon`
  adapter for the legacy call-site API; active toggles pass `filled` for the
  solid weight — no sparkles, no emoji glyphs in chrome). Animations:
  framer-motion, ≤ 240ms, running states use `ProgressDots`.
- Panel toggles belong in the activity rail, never the titlebar.
- Never hardcode colors — use `var(--*)` tokens (16 themes).
- New shadcn components: `npx shadcn@latest add <name>` — then fix the `@/`
  import to a relative path (alias is not configured) and adapt to
  react-resizable-panels v4 if it's the resizable component.
- Don't commit secrets; don't modify vendored repos (`opencode/`, `zed/`,
  `reference code/`) unless explicitly asked.
- **The ADE design is locked.** The chat transcript, tool one-liners, notices,
  runtime timeline, session rail, composer and dock have an approved look.
  Do not redesign, restyle or "improve" them on your own - no new visual
  treatments, no changed typography/spacing/colors/layout/motion unless the
  user explicitly asks for that specific change. New UI must reuse the
  existing tokens, components and patterns; when in doubt, keep it as it is.
