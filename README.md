<div align="center">

# Aleph

**The agentic coding studio where the agent works in *your* workspace — not in a chat window bolted onto an editor.**

[![Website](https://img.shields.io/badge/website-aleph.aethlon.xyz-0a0a0a?style=for-the-badge)](https://aleph.aethlon.xyz)
[![License](https://img.shields.io/badge/license-MIT-0a0a0a?style=for-the-badge)](LICENSE)
[![Downloads](https://img.shields.io/github/v/release/Aethlon/Aleph?style=for-the-badge&label=download&color=0a0a0a)](https://github.com/Aethlon/Aleph/releases)

[![Frontend checks](https://img.shields.io/github/actions/workflow/status/Aethlon/Aleph/.github/workflows/frontend-checks.yml?style=for-the-badge&label=frontend)](https://github.com/Aethlon/Aleph/actions/workflows/frontend-checks.yml)
[![Backend Linux](https://img.shields.io/github/actions/workflow/status/Aethlon/Aleph/.github/workflows/backend-linux-tests.yml?style=for-the-badge&label=backend%20linux)](https://github.com/Aethlon/Aleph/actions/workflows/backend-linux-tests.yml)
[![Backend Windows](https://img.shields.io/github/actions/workflow/status/Aethlon/Aleph/.github/workflows/backend-windows-tests.yml?style=for-the-badge&label=backend%20windows)](https://github.com/Aethlon/Aleph/actions/workflows/backend-windows-tests.yml)

[Website](https://aleph.aethlon.xyz) · [Download](#install) · [CLI](#cli--headless) · [Architecture](#architecture) · [Contributing](CONTRIBUTING.md)

</div>

---

Aleph is a desktop coding environment where an AI agent is a **participant in the same
workspace as you**: the same terminal, the same file tree, the same git repository, the same
running program.

It is a **Tauri v2** app — a Rust backend and a React frontend — built around one rule:
**Rust owns execution and durable state; the frontend owns presentation.** The agent loop is
owned in-process by Rust — no external agent runtime, no ACP. The harness owns the turn
lifecycle, sessions, runs, queue, steering, cancellation, recovery, permissions and
conversation history, and streams progress to the UI as events.

> **Status: pre-1.0 (0.1.0).** Interfaces, storage keys and the Tauri command surface can
> change without notice. Windows x64 is the tested platform. See [Current state](#current-state)
> before relying on anything here.

## Contents

- [Why Aleph](#why-aleph)
- [Highlights](#highlights)
- [Install](#install)
- [CLI & headless](#cli--headless)
- [Run from source](#run-from-source)
- [Build & test](#build--test)
- [Architecture](#architecture)
- [Current state](#current-state)
- [Contributing & security](#contributing--security)
- [License](#license)

## Why Aleph

| | |
| --- | --- |
| **Agent Desktop first** | Aleph opens on the **ADE** (Agent Desktop Experience): threads, runs, sub-agent DAGs, supervision, review and worktrees. The agent is a teammate with hands on the keyboard, not a sidebar suggestion box. |
| **No cloud required to think** | Your models, your keys, your machine. Connect OpenAI, Anthropic, Google, DeepSeek, OpenCode Go or any compatible endpoint — or run fully local with the optional Whisper dictation and local tooling. |
| **One binary, one window, no Electron** | Tauri links the system WebView, so the app stays small and native while shipping a real terminal, LSP, git and an indexer. |
| **Everything is inspectable** | The optional dashboard at [aleph.aethlon.xyz](https://aleph.aethlon.xyz) is the cloud side: linked devices, approvals and EVO learning telemetry — all opt-in. Cloud runs are planned, not live yet; we will implement them in a future release. |

## Highlights

- **Agentic editing** — the Rust harness owns the turn lifecycle; sub-agents and DAG
  pipelines run under `swarm.*` and are observed live in the Orbit console. Agents are
  observers, not managers.
- **Provider-agnostic** — OpenAI, Anthropic, Google, DeepSeek, OpenCode Go (API-key provider,
  not OAuth) and custom endpoints. Model providers only; external coding-agent CLIs are not
  executors.
- **Real terminals** — PTY-backed, split, with shell integration and hand-off between the
  agent and your shell. A foreground agent command yields to a steer by promoting itself to a
  background job.
- **Workspace indexing & memory** — the tree-sitter indexer (**VANTA**) extracts symbols,
  imports and AST chunks for Rust, TypeScript/TSX, JavaScript, Python, Go, C and C++ into
  per-project SQLite, feeding hybrid FTS + symbol search, a knowledge graph, and
  agent-facing memory with scopes and provenance.
- **LSP integration** — a Rust proxy fronts external language servers and streams
  diagnostics, hover, completion, rename, references, document symbols, code actions and
  formatting.
- **Git with worktrees & checkpoints** — in-process `git2` operations, per-thread worktree
  isolation, review diffs from the stored base SHA, and restorable checkpoints (git trees,
  not stash entries).
- **Remote, CLI & headless** — SSH server profiles with encrypted credentials, an
  authenticated loopback daemon with a `/remote` console, and a terminal CLI that drives the
  desktop harness over HTTP/SSE rather than embedding a second loop. A standalone
  `haru-server` covers headless PR/bug/edit tasks with its own limited loop and
  server-local store.
- **Crew** — persistent bot teammates with their own threads, inbox and unread state in a
  dedicated Crew window.
- **EVO** — opt-in recursive learning: signed strategies, automatic rollback when success
  drops below 55% after 20+ trials, and full telemetry deletion from the dashboard.
- **Token-driven themes** — light and dark palettes applied through CSS variables, with no
  hardcoded colours in the chrome.

## Install

Installers are built by **continuous delivery** — every `v*` tag produces a GitHub Release
with installers for every platform and a `SHA256SUMS.txt`:

| Platform | Installer |
| --- | --- |
| Windows x64 | NSIS setup `.exe` (+ `.msi`) |
| macOS | `.dmg` (Apple Silicon and Intel) |
| Linux x64 | `.AppImage`, `.deb`, `.rpm` |

**Download:** [github.com/Aethlon/Aleph/releases](https://github.com/Aethlon/Aleph/releases)

The release flavor is **ADE-only**: the Agent Desktop and Crew window, without the IDE,
Monaco editor or VANTA viewer — a smaller, faster download.

> **Unsigned preview builds.** Installers are not code-signed yet, so Windows SmartScreen
> ("More info → Run anyway") and macOS Gatekeeper (right-click → Open, or
> `xattr -dr com.apple.quarantine`) will warn on first launch. Step-by-step instructions,
> checksum verification and the signing roadmap live in
> [`docs/INSTALLERS.md`](docs/INSTALLERS.md).

## CLI & headless

The same harness is available from the terminal. `haru` is a pure Rust CLI/TUI that talks to
the desktop over loopback HTTP + SSE, a configured `haru-server`, or a local `haru-server`
subprocess — it is not a second agent loop.

```powershell
pwsh scripts/install-cli.ps1   # install the haru shim on PATH
haru connect                   # choose a provider and paste a key
haru                           # open the terminal agent window
haru --demo                    # try it offline with a scripted run
haru "add a health endpoint and run the tests"
```

Portable CLI and headless server binaries (`haru`, `haru-server`) are published by the
`release-binaries` workflow. For the full command reference, the remote/headless modes and
the honest status table, see [`docs/CLI.md`](docs/CLI.md),
[`docs/HEADLESS_AGENTS.md`](docs/HEADLESS_AGENTS.md) and [`docs/BINARIES.md`](docs/BINARIES.md).

## Run from source

**Requirements**

- Node.js 20+ (CI uses Node 22)
- Rust **1.95.0** — pinned as `1.95.0-x86_64-pc-windows-gnu` in `rust-toolchain.toml`. On
  Linux/macOS hosts, set `RUSTUP_TOOLCHAIN` to your own 1.95.0 toolchain instead of editing
  that file.
- Windows: the WebView2 runtime and the
  [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/)
- Python 3.10+ (tooling only, not the app)

```bash
git clone --recurse-submodules https://github.com/Aethlon/Aleph.git
cd Aleph/apps/desktop
npm install
npm run tauri dev        # Vite dev server + Rust backend, opens the app window
```

Frontend-only iteration:

```bash
cd apps/desktop
npm run dev              # Vite only
```

Build the ADE-only bundle locally with `npm run tauri:ade` (or `npm run build:ade` for the
frontend alone, output in `apps/desktop/dist-ade/`).

## Build & test

```bash
cd apps/desktop
npm run build          # tsc + UI audit + vite build + chunk guard
npm run build:ade      # same pipeline for the ADE-only bundle (dist-ade/)
npm run test           # vitest, single run
npm run lint           # eslint
npx tsc --noEmit       # type check
```

```bash
cargo check            # Rust workspace check (repo root; first run takes minutes)
cargo test             # Rust workspace tests
```

CI runs the same gates on every push and pull request:

| Workflow | What it checks |
| --- | --- |
| [`frontend-checks.yml`](.github/workflows/frontend-checks.yml) | `tsc`, ESLint, Vitest and the production build |
| [`backend-windows-tests.yml`](.github/workflows/backend-windows-tests.yml) | rustfmt (changed files), Clippy, `cargo check`, `cargo test` on Windows GNU |
| [`backend-linux-tests.yml`](.github/workflows/backend-linux-tests.yml) | `cargo test`, Clippy, `cargo check` and the Linux smoke test |

**Linux headless smoke test** — the server + CLI path has an end-to-end test on Linux:

```bash
bash scripts/linux-smoke.sh
```

It builds `haru-server` and `haru-cli`, runs the server against a deterministic mock
provider, and checks health, auth, task creation, SSE events, artifact/diff, cancellation,
CLI connect and clean shutdown. Success ends with `LINUX SMOKE OK`. See
[`docs/LINUX_SMOKE.md`](docs/LINUX_SMOKE.md) for scope.

## Architecture

| Document | What it covers |
| --- | --- |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Target monorepo, ownership rules, where new code goes |
| [`AGENTS.md`](AGENTS.md) | Repo map, conventions, verification checklist |
| [`docs/UI_STYLE_GUIDE.md`](docs/UI_STYLE_GUIDE.md) | **Mandatory** before frontend work: tokens, layout contract, theming |
| [`docs/FUNCTIONAL_CHECKLIST.md`](docs/FUNCTIONAL_CHECKLIST.md) | Subsystem-by-subsystem behaviour, events, commands and tests |
| [`docs/AGENT_RUNTIME_PLAN.md`](docs/AGENT_RUNTIME_PLAN.md) · [`docs/VANTA_WORLD.md`](docs/VANTA_WORLD.md) | The owned Rust agent runtime and the agent-facing world/memory model |
| [`docs/AGENTIC_LOOP.html`](docs/AGENTIC_LOOP.html) | Visual walkthrough of the loop, memory, Code Mode and self-evolving parts |
| [`docs/INSTALLERS.md`](docs/INSTALLERS.md) | CD pipeline, unsigned-install instructions, signing roadmap and binary sizes |

### Project layout

```
apps/desktop/            React 19 + Vite 7 + Tailwind v4 UI (Zustand, framer-motion, Monaco)
  src/                     bootstrap, surfaces (ADE + IDE), components, features, stores
  src/packages/            logical frontend packages (ui, motion, workbench, agent-ui, ...)
  src-tauri/               Rust Tauri v2 app (agent harness, indexer, LSP proxy, memory, git)
apps/mobile/             Expo companion app (Aleph Remote)
crates/                  Reusable Rust crates — never depend on Tauri
  haru-host, haru-protocol, haru-runtime, haru-orchestrator, haru-gateway,
  haru-cli, haru-server, haru-crew, haru-quality, haru-telemetry, aethlon-connect,
  vanta-core, vanta-index, vanta-parser, vanta-query, vanta-world, ...
packages/                Destination for promoted frontend packages
docs/                    Design system, plans, reference notes
scripts/                 Release and verification tooling (PowerShell/Node)
```

The only vendored upstream is `crates/mermaid-rs-renderer` (a git submodule, compiled in —
see the notices below). Everything else in this repository is Aleph's own code.

> **A note on names.** The repository and product are **Aleph**; the desktop app, CLI,
> crates and binaries still carry the historical **HARU** (`haru`, `haru-server`) names
> internally.

## Current state

Aleph is pre-1.0 and parts of it are still in motion. Known limitations from
[`docs/FUNCTIONAL_CHECKLIST.md`](docs/FUNCTIONAL_CHECKLIST.md) include TypeScript-flavoured
indexing of plain `.js`/`.jsx`, plaintext fallback for a few chat code-block languages, and
numerically-enforced editor contrast. That document is the source of truth for
subsystem status.

## Contributing & security

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Security reports go through
[`SECURITY.md`](SECURITY.md) — never open a public issue for a vulnerability. Usage
questions: [`SUPPORT.md`](SUPPORT.md).

## License

Aleph is licensed under the **MIT License** — see [`LICENSE`](LICENSE). The `license` field
is recorded as `MIT` in `apps/desktop/src-tauri/Cargo.toml`, `apps/desktop/package.json`, and
the workspace in the root `Cargo.toml`.

Third-party terms are unaffected by the MIT license and are recorded in [`NOTICE`](NOTICE)
and [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md) — in particular the Apache-2.0
Graphify-derived ports and the vendored MIT `mermaid-rs-renderer`, whose notices must travel
with distributed copies.

<div align="center">

**[Website](https://aleph.aethlon.xyz) · [Download](https://github.com/Aethlon/Aleph/releases) · [Dashboard](https://aleph.aethlon.xyz/dashboard)**

</div>
