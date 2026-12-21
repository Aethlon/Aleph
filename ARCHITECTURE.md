# Aleph Architecture

**Status:** the physical tree now follows this structure. `apps/desktop/` holds
the React UI, `apps/desktop/src-tauri/` the Tauri app crate, and `crates/` the
reusable Rust crates; the Rust workspace root is the repository root. Frontend
packages still live logically under `apps/desktop/src/packages/` until they are
promoted to the root `packages/`. Read with `AGENTS.md`.

The goal is a feature-modular architecture with one owner per concern, not a new
abstraction for every folder.

## 1. Target monorepo

```text
HARU/
├─ apps/
│  ├─ desktop/
│  │  ├─ src/                      # React bootstrap, providers, surfaces
│  │  │  ├─ bootstrap/
│  │  │  ├─ providers/
│  │  │  └─ surfaces/
│  │  │     ├─ ide/
│  │  │     └─ ade/
│  │  ├─ src-tauri/                # Tauri app crate: main.rs, lib.rs,
│  │  │                           # commands per feature, capabilities, conf
│  │  └─ package.json
│  ├─ cli/                        # future home of crates/haru-cli
│  └─ server/                     # future home of crates/haru-server
├─ packages/                      # frontend, reusable
│  ├─ ui/                         # tokens, themes, primitives, patterns, icons
│  ├─ motion/                     # durations, easings, springs, variants, primitives
│  ├─ workbench/                  # shell, navigation, docking, layout presets
│  ├─ agent-ui/                   # transcript, composer, reasoning, tools, approvals
│  ├─ editor/                     # Monaco integration, editor commands, viewstate
│  ├─ explorer/                   # file tree, outline, project context
│  ├─ terminal/                   # xterm integration, splits, task manager
│  ├─ review/                     # diffs, review, checkpoints
│  ├─ canvas/                     # component/prototype/automation canvases
│  ├─ intelligence/               # Vanta universe and graph visualisations
│  ├─ markdown/                   # streaming markdown, GenUI blocks, citations
│  ├─ settings/                   # settings shell, tabs, validation
│  ├─ commands/                   # command registry and shortcuts
│  ├─ contracts/                  # generated Rust -> TS types and command names
│  ├─ transport/                  # Tauri IPC, daemon HTTP/SSE, selection
│  └─ testing/                    # fixtures, fake IPC, MSW handlers
├─ crates/                        # Rust, reusable
│  ├─ haru-protocol/              # wire types, events, ids (no Tauri, no DB)
│  ├─ haru-host/                  # host boundary
│  ├─ haru-storage/               # DB, migrations, project/global stores
│  ├─ haru-session/               # thread/session selection, liveness, queue view
│  ├─ haru-agent/                 # execution kernel: loop, harness, subagent, tools
│  ├─ haru-orchestrator/
│  ├─ haru-gateway/
│  ├─ haru-runtime/
│  ├─ haru-lsp/                   # LSP manager, proxy, install, agent view
│  ├─ haru-terminal/              # PTY and terminal sessions
│  ├─ haru-remote/                # SSH profiles, SFTP, forwarding, pairing
│  ├─ haru-memory/
│  ├─ haru-security/
│  ├─ haru-config/
│  ├─ haru-telemetry/
│  ├─ haru-vanta/
│  └─ vanta-*/
├─ scripts/                       # release and verification entry points (pwsh, mjs)
└─ docs/
```

## 2. Current -> target mapping

The physical move has been applied: the "Today" column records the pre-move
location, the "Target" column where that subtree now lives.

| Today | Target | Notes |
|---|---|---|
| `backend/` (Tauri app crate) | `apps/desktop/src-tauri/` | Done; the workspace root is now the repo root. |
| `backend/crates/haru-cli` | `apps/cli/` | Already a separate binary. |
| `backend/crates/haru-server` | `apps/server/` | Already a separate binary. |
| `backend/crates/haru-host`, `haru-runtime`, `haru-orchestrator`, `haru-gateway`, `haru-config`, `haru-telemetry` | `crates/` | Already real crate boundaries. |
| `backend/crates/vanta-*` | `crates/vanta-*` | Keep names. |
| `crates/mermaid-rs-renderer` | stay a workspace member (git submodule) | Vendored; not Aleph code. |
| `backend/src/agent` + `backend/src/swarm` | `crates/haru-agent/` | One kernel; sub-agents are bounded instances. |
| `backend/src/db`, `memory` stores | `crates/haru-storage/` | Rust owns all DB access. |
| `backend/src/lsp` | `crates/haru-lsp/` | Process lifecycle stays Rust. |
| `backend/src/remote_servers.rs`, `network/remote.rs` | `crates/haru-remote/` | |
| `backend/src/vanta` | `crates/haru-vanta/` | On top of `vanta-*`. |
| `frontend/src/design-system` | `packages/ui` + `packages/motion` | Logical today. |
| `frontend/src/workbench` | `packages/workbench` | Logical today. |
| `frontend/src/agent-window` | `packages/agent-ui` + `apps/desktop/src/surfaces/ade` | Split shared agent UI from ADE composition. |
| `frontend/src/layouts` | `packages/workbench` + `apps/desktop/src/surfaces/ide` | |
| `frontend/src/features/*` | `packages/*` or `apps/desktop/src/features/*` | Promote only when reused. |
| `frontend/src/components/ui` | `packages/ui/primitives` | |
| `frontend/src/lib/api` | `packages/transport` + `packages/contracts` | Generate types from Rust. |
| `frontend/src/store` | surface state stays in `apps/desktop`; shared stores in `packages/*` | Mirrors only; Rust is authority. |

## 3. Ownership rules

- **Rust owns execution and durable state:** the harness loop, sessions, runs, claims,
  queue, steering, cancellation, recovery, permissions, LSP processes, PTY,
  conversation history and database. The frontend never owns a second copy.
- **Frontend owns presentation:** active surface, navigation stack, selected thread
  in view, scroll, drafts, panel layout, animations and presentation preferences.
- **One surface host:** ADE and IDE are two compositions in one physical window.
  A feature is not duplicated per surface.
- **Tauri is the desktop adapter:** commands are thin wrappers over crates. No
  business rule lives in a Tauri handler.
- **CLI and server depend on crates, not the desktop UI.** The CLI talks to the
  daemon; the daemon and desktop call the same session/runtime services.
- **No cross-layer imports:** `packages/ui` never imports a surface; a surface may
  import packages; crates never import `apps/desktop`.

## 4. Where new code goes

| You are adding… | Put it in |
|---|---|
| A design token, primitive or pattern | `packages/ui` (today `apps/desktop/src/design-system`) |
| An animation constant or primitive | `packages/motion` |
| Shell/navigation/layout behaviour | `packages/workbench` |
| Transcript, composer, tool-call or approval UI | `packages/agent-ui` |
| A new IDE feature panel | `apps/desktop/src/features/<name>` or `packages/<name>` if reused |
| A new ADE-only composition | `apps/desktop/src/surfaces/ade` |
| A Tauri command | `apps/desktop/src-tauri/src/commands/<feature>.rs` (thin) |
| Loop, session, queue or recovery logic | `crates/haru-agent` / `haru-session` |
| DB schema or query | `crates/haru-storage` |
| LSP lifecycle/install/proxy | `crates/haru-lsp` |
| Shared wire type | `crates/haru-protocol` (then regenerate `packages/contracts`) |
| A test fixture | `packages/testing` |

## 5. Extraction rules

1. No big-bang move. Extract one package or crate at a time, with a re-export shim at
   the old path until every caller is migrated.
2. A new package needs a real boundary and at least two consumers, or a clear
   ownership reason (security, testability, lazy chunk). Do not create packages for
   organisational symmetry.
3. Stay on npm until the first real pnpm workspace extraction is justified; then
   migrate lockfile and CI together.
4. Every extraction keeps `npx tsc --noEmit`, lint, the full Vitest suite, the Vite
   production build and the chunk guard green.
5. Rust extraction keeps `cargo check`, `cargo test --lib` (on a working test host)
   and the desktop `tauri build --no-bundle` green.
6. Layout changes are versioned and migrated; never discard a user's persisted layout.

## 6. Build and verification

```powershell
cd apps/desktop
npx tsc --noEmit
npm run lint
npm run test
npm run build                 # includes chunk-graph guard

cd ../..
cargo check
cargo test --lib
```

Release packaging remains `pwsh scripts/build-release.ps1` followed by
`pwsh scripts/verify-release.ps1`.

## 7. Phases

| Phase | Deliverable |
|---|---|
| 0 | Repo hygiene: clean commit, submodule init, toolchain pin, working Windows test runner, CI gates. |
| 1 | Design tokens + audit guard (`packages/ui`, `packages/motion` logical). |
| 2 | Shared workbench shell and navigation (`packages/workbench`). |
| 3 | One agent loop/thread state and one history builder (`haru-agent`, `haru-session`). |
| 4 | One permission boundary, kernel instances for sub-agents, remove the TS orchestrator loop. |
| 5 | Contracts generation and transport completion. |
| 6 | Physical package/crate promotion (pnpm workspace, crate extraction) once boundaries are stable. |
| 7 | Release hardening: version, signing, clean-VM smoke. |

Logical directories are the current stage; the tree above is the destination, not a claim
about what exists on disk.
