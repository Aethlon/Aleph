# HARU open-source readiness checklist

Status of everything that must be true before this repository goes public.
Each item is **Done**, **Partial** or **Blocked**, with the reason. Items are
verified against the working tree at the time of writing (version 0.1.0).

**Overall: NOT ready.** The license blocker is closed; the remaining blockers
(repository history/size) plus several hygiene fixes stand between this tree
and a public push.

---

## 1. License decision — ✅ DONE

HARU is licensed under the **MIT License**: [`LICENSE`](../LICENSE) contains
the full official MIT text (Copyright (c) 2026 Haru contributors), and the
license is recorded as `license = "MIT"` in
`apps/desktop/src-tauri/Cargo.toml`, as `"license": "MIT"` in
`apps/desktop/package.json`, and in the workspace package defaults in the
root `Cargo.toml`. Crates under `crates/` already declare MIT, except the
VANTA graph crates, which declare `MIT OR Apache-2.0` because the
Graphify-derived ports they contain remain available under Apache-2.0 in
addition to MIT (see `NOTICE`). `NOTICE` and `THIRD-PARTY-NOTICES.md` are
independent of HARU's own license choice and remain in place.

## 2. History & secret scan — ⚠️ PARTIAL / BLOCKED

- **Partial:** a pattern scan of tracked files (`api_key`/`secret`/`token`
  assignments) found no real credentials — hits are fake test fixtures
  (`apps/desktop/src/lib/remote/__tests__/pairing.test.ts`,
  `scripts/fixtures/fake-daemon.mjs`, `fake-server.mjs`,
  `remoteConsole.html`). No tracked `.env`, `*.key`, `.pem`, or database files.
- **Blocked:** no full-history scan has been run. Before publishing, run a
  history-wide scanner (e.g. gitleaks/trufflehog over all refs and the full
  pack) and manually review the fixture hits. If anything real is found,
  rotate it and rewrite history *before* the first public push — after
  publishing it is too late.
- The updater (minisign) private key must remain outside the repo: `*.key`
  and `.tauri/` are git-ignored. Confirm the key is backed up offline by the
  owner; losing it means existing installs can never be updated.

## 3. Repository size — ⛔ BLOCKED

`git count-objects -vH` reports a **2.21 GiB pack** (4 packs, ~15,900 objects)
for ~2,233 tracked files. No currently-tracked file exceeds 2 MB, so the bulk
is historical blobs. GitHub rejects pushes over 100 MB per file and warns
above 50 MB; a 2.2 GiB pack will not publish cleanly and will make every
clone painful. **Before publishing:** audit large historical blobs
(`git rev-list --objects --all | git cat-file --batch-check`) and almost
certainly rewrite history with `git filter-repo` (the natural moment is the
same one used to drop any leaked locals found in §2), then force-push the
cleaned history as the public `master`.

## 4. Tracked local data — ⛔ BLOCKED (small fixes)

`.gitignore` is broadly correct (`.haru/`, `node_modules/`, `target/`,
`dist-release/`, `vanta.db*`, `.env*`, `*.key`), but gitignore does not
untrack already-tracked files, and some locals are tracked:

- **`.haru/context.json` is tracked** and contains an absolute local path
  (`C:\Users\<user>\...\HARU`). Untrack it (`git rm --cached`) before
  publishing; anyone cloning today receives the author's machine layout.
- **`.commandcode/taste/taste.md`** is tracked — a local tool artifact.
  Decide intentionally: drop it or keep it as a documented project file.
- **`telemetry-out/`** is tracked (currently just its own `.gitignore`).
  Confirm nothing else lands there; telemetry output should stay local.
- Root `haru` / `haru.cmd` launcher scripts are tracked. Confirm they are
  intended public entry points (and contain no machine-specific paths)
  before publishing.

Also note the working tree must be clean for a release build
(`scripts/build-release.ps1` requires it): publish from a clean checkout,
not from a tree with in-progress edits.

## 5. Submodules — ⚠️ PARTIAL

`.gitmodules` lists 8 submodules, but only **one is in the index**:
`crates/mermaid-rs-renderer` (mode 160000), and it is currently
**uninitialised** (`git submodule status` shows `-7ff1196…`). The other
seven entries (`graphify`, `zed`, `opencode`, `firstmate`,
`reference code/atrium|opencode|pi`) have **no index entries** — they are
stale `.gitmodules` lines left over from a previous layout (their territory
is now the git-ignored `ref/` directory).

Fix before publishing: either delete the seven stale entries from
`.gitmodules` (recommended — `ref/` is deliberately private), or re-add them
intentionally. Keep `mermaid-rs-renderer`: it is a real workspace member and
path dependency compiled into the binary, so a fresh clone needs
`git submodule update --init` (documented in `README.md`). Re-verify its MIT
attribution travelled into `NOTICE` (it has — §2 of `NOTICE`).

## 6. CI — ✅ DONE (verify green on the public repo)

Three workflows exist in `.github/workflows/`:

- `frontend-checks.yml` — Node 22, `tsc --noEmit`, eslint, vitest, production
  Vite build (includes the chunk-graph guard). No secrets, `contents: read`.
- `backend-windows-tests.yml` — pinned GNU toolchain (fmt, clippy, check,
  test) on Windows. This gate validates the 1.95.0 GNU pin.
- `backend-linux-tests.yml` — Linux backend tests.

They trigger on PRs and pushes to `main`/`master` with read-only permissions
and concurrency cancellation. Remaining work is only operational: confirm all
three are green on the public repository's first push, and add a secrets
scan job (gitleaks) once §2 closes (§1 is done).

## 7. Signing & release — ⚠️ PARTIAL / BLOCKED

- **Done:** release pipeline exists — `scripts/build-release.ps1` produces
  signed updater bundles + manifest, `scripts/verify-release.ps1` verifies
  hashes, manifest encoding and signatures. `RELEASE_NOTES.md` is maintained
  (Unreleased section + 0.1.0 notes).
- **Blocked:** (a) updater signing-key custody is an owner responsibility
  (offline backup of the minisign private key — loss is unrecoverable for
  installed clients); (b) Windows code-signing (Authenticode) status is
  unconfirmed — unsigned installers will trigger SmartScreen. Decide before
  the first public release. (The former license blocker in §1 is closed.)

## 8. Community files — ✅ DONE

`README.md` (rewritten for the current layout), `CONTRIBUTING.md` (with DCO
recommendation), `SECURITY.md` (private vulnerability reporting),
`CODE_OF_CONDUCT.md` (Contributor Covenant 2.1), `SUPPORT.md`,
`GOVERNANCE.md`, `CODEOWNERS`, `.github/ISSUE_TEMPLATE/` (bug / feature /
question + config) and `.github/PULL_REQUEST_TEMPLATE.md` are all in place.
Two placeholders remain for the owner: the `CODEOWNERS` handle
(`@Aethlon` → maintainers team) and the code-of-conduct contact in
`CODE_OF_CONDUCT.md`.

## 9. What is deliberately private

These stay out of the public repository by design:

- `ref/` — fresh reference checkouts of upstream projects (read-only
  research material, git-ignored). Never publish them as HARU source.
- Local app data: `.haru/`, OS app-data stores (HARU databases, Vanta
  indexes, provider tokens, encrypted SSH/database credentials).
- Secrets and keys: `.env*` (only `.env.example` with placeholders is
  public), `*.key`, `.tauri/` signing material, pairing tokens.
- Build/release output: `target/`, `dist-release/`, `node_modules/`.
- Telemetry output (`telemetry-out/`) and any per-machine tooling state
  (`.commandcode/`, `.kiro/`, `.agents/` are git-ignored).

## Remaining owner decisions (in order)

1. **Confirm the public-history plan**: full-history secret scan, large-blob
   audit, `git filter-repo` rewrite, untrack `.haru/context.json` et al. —
   then publish the cleaned history.
2. **Submodule cleanup**: remove the seven stale `.gitmodules` entries;
   confirm `mermaid-rs-renderer` init instructions.
3. **Signing**: confirm minisign key custody/backup; decide on Authenticode.
4. **Community placeholders**: maintainers team handle in `CODEOWNERS`;
   conduct contact in `CODE_OF_CONDUCT.md`.

Until 1–2 are done, treat this repository as private-preview source, not a
public release artifact.
