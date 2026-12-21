# Contributing to Aleph

Thank you for your interest. Aleph (the desktop app; crates, binaries and
events still carry the `haru` name) is pre-1.0 (0.1.0) and is licensed under
the **MIT License** — see [`LICENSE`](LICENSE). Contributions are accepted
under the MIT License, subject to the
[DCO](#developer-certificate-of-origin-dco) sign-off below. For anything
beyond a small fix, agree scope with a maintainer first (use an issue or
[GitHub Discussions](SUPPORT.md)).

## Prerequisites

- **Node.js 20+** (CI runs Node 22). The desktop app lives in `apps/desktop/`.
- **Rust 1.95.0** via `rustup`. This repo pins `1.95.0-x86_64-pc-windows-gnu`
  in `rust-toolchain.toml`. On non-Windows hosts, set `RUSTUP_TOOLCHAIN` to
  your own 1.95.0 toolchain instead of editing that file.
- **Windows WebView2 runtime**, plus the
  [Tauri v2 platform prerequisites](https://v2.tauri.app/start/prerequisites/).
- Python 3.10+ only if you work on tooling.

## Build and test

```bash
# Frontend (apps/desktop)
npm install
npm run dev            # Vite dev server (frontend only)
npm run tauri dev      # Vite + Rust backend, opens the app window
npm run build          # tsc + UI audit + vite build + chunk-graph guard
npm run build:ade      # ADE-only release bundle (dist-ade/, what tags ship)
npm run test           # vitest
npm run lint           # eslint
npx tsc --noEmit       # type check

# Rust (repo root) — first `cargo check` takes several minutes
cargo check
cargo test
```

A frontend change is not done until **all four** are clean: `npx tsc --noEmit`,
`npm run lint`, `npm run test`, `npm run build`. A Rust change requires
`cargo check` from the repo root (`cargo fmt` and clippy run in CI).

## Code style

- **Frontend work must follow [`docs/UI_STYLE_GUIDE.md`](docs/UI_STYLE_GUIDE.md).**
  It is mandatory: CSS tokens only (never hardcode colours — 16 themes exist),
  `@phosphor-icons/react` icons via the `PhosphorIcon` adapter, frame-motion
  animations ≤ 240ms, `ProgressDots` for running states.
- Everything is named `Haru` / `haru:` / `haru-*` (events, storage keys,
  classes, types) — never introduce legacy names.
- Backend event namespaces (`agent-stream:*`, `session.*`, `swarm.dag.*`,
  `world.*`, `lsp-*`, …) are a frontend contract: do not rename them.
- No lazy chunk may import an HTML entry module — the Vite chunk guard in
  `npm run build` enforces this; keep the shared chunk set narrow.
- Attachments of generated or machine-specific state (databases, caches, logs,
  API responses, credentials) never belong in the repo.

## Package structure and ownership

- **Rust owns execution and durable state** (harness loop, sessions, runs,
  queue, permissions, LSP processes, PTY, conversation history, database).
  The frontend never owns a second copy. Tauri commands are thin wrappers over
  `crates/`; no business rule lives in a Tauri handler.
- Crates under `crates/` must never depend on Tauri or on `apps/desktop`.
- New frontend code goes in the logical packages under
  `apps/desktop/src/packages/` (`ui`, `motion`, `workbench`, `agent-ui`, …) or
  in `apps/desktop/src/features/<name>`; see the placement table in
  [`ARCHITECTURE.md`](ARCHITECTURE.md) §4.
- Reference checkouts (`ref/`, vendored upstreams) are read-only reference
  material. Do not import from them, build against them, or treat them as
  dependencies.

### Ownership

Module ownership is recorded in [`CODEOWNERS`](CODEOWNERS) and described in
[`GOVERNANCE.md`](GOVERNANCE.md). If you touch an area you do not own, expect an
owner review. New subsystems should claim an owner in the same PR.

## Pull request expectations

- Open an issue first for anything beyond a small fix, so scope can be agreed
  before you invest time.
- Keep PRs focused; one concern per PR. Describe the change, how you tested it,
  and screenshots for UI changes.
- Run the full gate above (frontend four + `cargo check` when Rust changes).
- **No secrets in any PR** — no API keys, tokens, passwords, signing keys, or
  real user data in code, tests, fixtures or screenshots. Use obviously-fake
  fixture values.
- Add a `RELEASE_NOTES.md` entry for user-visible changes.
- Sign off your commits (see DCO below).

## Developer Certificate of Origin (DCO)

Contributions are accepted under the
[Developer Certificate of Origin 1.1](https://developercertificate.org/):
sign off every commit with

```bash
git commit -s
```

which adds a `Signed-off-by: Your Name <you@example.com>` trailer certifying
you wrote the change (or have the right to submit it) under the project's
license. By submitting a contribution under the DCO sign-off, you license it
under the MIT License (see [`LICENSE`](LICENSE)) on the same terms as the
project. **DCO is recommended over a CLA** for this project: it is lightweight,
does not transfer copyright (you retain copyright in your contribution), and
matches how most open-source Rust/TS projects operate.

## Reporting bugs and vulnerabilities

Bugs: use the [bug report template](.github/ISSUE_TEMPLATE/bug_report.yml) with
reproduction steps and **redacted** logs. Vulnerabilities: follow
[`SECURITY.md`](SECURITY.md) — never open a public issue for an exploit.
