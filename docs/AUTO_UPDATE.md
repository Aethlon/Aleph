# HARU auto-update

How HARU updates itself, what keys are involved, and what a maintainer has to do
by hand.

> **Status of the placeholders in this repo.** `apps/desktop/src-tauri/tauri.conf.json` ships
> `plugins.updater.pubkey` as an **empty string** and the release script is what
> fills it in. That is deliberate: a *wrong* public key silently breaks every
> signature check, an *empty* one is detectable and the app can say so. Until you
> cut a release through `scripts/build-release.ps1`, a HARU build carries no
> public key and reports "updates are not configured in this build". The signing
> keypair does **not** exist in this repo either — it is generated locally on
> first release build and is deliberately not committed. See
> [Generate or rotate the keypair](#3-generate-or-rotate-the-keypair).

---

## 1. How the mechanism works, end to end

```
HARU starts
   │
   ├─ user opens the version menu in the title bar
   │     apps/desktop/src/components/UpdateChecker.tsx
   │
   ├─ invoke('haru_updater_status')            ──►  apps/desktop/src-tauri/src/updater.rs
   │     reads plugins.updater out of the config that
   │     tauri::generate_context!() embedded at compile time.
   │     pubkey empty / no endpoint ⇒ configured: false, with a reason.
   │
   ├─ invoke('haru_check_for_update')          ──►  tauri_plugin_updater
   │     1. GET  plugins.updater.endpoints[0]      (https, mandatory)
   │     2. parse the static manifest (version + platforms[target-arch])
   │     3. semver compare against the running version;
   │        equal or older ⇒ "no update", stop here
   │     4. remember the pending update in Tauri state
   │
   ├─ user clicks "Install update"
   │     invoke('haru_install_update')         ──►  tauri_plugin_updater
   │     1. download platforms["windows-x86_64"].url to a temp file
   │        (emits `haru:update-progress` events for the progress bar)
   │     2. base64-decode platforms[...].signature, minisign-verify it
   │        against plugins.updater.pubkey  ◄── THE TRUST ANCHOR
   │     3. abort on mismatch — the file is never executed
   │     4. run the NSIS installer with /P /UPDATE /R
   │     5. Windows quits HARU as part of step 4 (installer limitation)
   │
   └─ invoke('haru_relaunch')                  ──►  AppHandle::request_restart
         HARU comes back up on the new version
```

### The commands

All four are real `#[tauri::command]`s in `apps/desktop/src-tauri/src/updater.rs`, and all four
are in the `tauri::generate_handler![]` list in `apps/desktop/src-tauri/src/lib.rs`.
`apps/desktop/src/lib/__tests__/updater.test.ts` reads `apps/desktop/src-tauri/src/lib.rs` and
fails if a name ever drifts out of that list.

| Command | Signature | Notes |
|---|---|---|
| `haru_updater_status` | `(AppHandle) -> UpdaterStatus` | Sync. Never fails; "not configured" is a *result*, not an error. |
| `haru_check_for_update` | `(AppHandle, State<PendingUpdate>) -> Option<UpdateMetadata>` | Parks the pending `Update` in app state. |
| `haru_install_update` | `(AppHandle, State<PendingUpdate>) -> ()` | Takes the parked update; a second call with nothing pending is an error. |
| `haru_relaunch` | `(AppHandle) -> ()` | `request_restart`, the same primitive `tauri-plugin-process` uses. |

### Why it goes through Rust instead of `@tauri-apps/plugin-updater`

The plugin's JS API has no "is an updater configured?" call. On a build whose
`pubkey` is empty, `check()` succeeds (it only parses the manifest) and the
failure lands in `downloadAndInstall()` as a minisign decode error — which reads
to a user as "the download was corrupt", not as "this build cannot update".
Routing through Rust buys an honest answer up front, and it keeps the
`tauri-plugin-updater` version lockstep decision in one file (`Cargo.toml`)
instead of two.

Consequence: **`@tauri-apps/plugin-updater` is deliberately not an npm
dependency.** If you add it later, its version must equal the Rust crate's
(`=2.12.0`).

### Platform key

The manifest's `platforms` keys are `{{target}}-{{arch}}`. On Windows x64 that
is `windows-x86_64`; `scripts/build-release.ps1` derives it from
`PROCESSOR_ARCHITEW6432` / `PROCESSOR_ARCHITECTURE` rather than hardcoding it.
Tauri validates **every** entry in the manifest before it looks at `version`, so
a half-filled `platforms` map fails the whole check.

One key serves both installer flavours: HARU bundles NSIS *and* MSI
(`bundle.targets: "all"`), but the plugin decides what it is looking at by
sniffing the downloaded bytes — `infer::app::is_exe` / `extract_exe` for a raw
installer, `extract_zip` for a zipped one, and inside a zip an `.exe` versus an
`.msi` (`tauri-plugin-updater/src/updater.rs`). Only one of the two can be served
under that key, so the release script publishes the NSIS artifact.

### What `createUpdaterArtifacts: true` actually produces

`true` is "v2" mode: tauri-bundler signs the installers themselves. Verified on
this machine, in `target/release/bundle/`:

```
nsis\haru_0.1.0_x64-setup.exe          <- this is also the manual installer
nsis\haru_0.1.0_x64-setup.exe.sig
msi\haru_0.1.0_x64_en-US.msi
msi\haru_0.1.0_x64_en-US.msi.sig
```

The string value `"v1Compatible"` would instead emit *zipped* bundles — an
`.nsis.zip` and an `.msi.zip`, each with its own `.sig`. The plugin handles both
shapes, and `scripts/build-release.ps1` step 7 accepts both, so flipping the flag
does not silently break publishing. `true` is correct here: the manifest is
regenerated per release, so there is no v1 client left to stay compatible with.

---

## 2. The keys

There are exactly two, and they are a minisign keypair.

| | What it is | Where it lives | Committed? |
|---|---|---|---|
| **Private key** | minisign secret key. Signs each release artifact. | `~/.tauri/haru-updater.key` by default, overridable with `$env:HARU_UPDATER_KEY`. | **NEVER.** `.gitignore` excludes `*.key` and `.tauri/`. |
| **Public key** | minisign public key. Embedded in the binary; verifies each download. | Compiled into the app as `plugins.updater.pubkey`. The `<key>.key.pub` file beside the private key is the source the build script reads. | The `.pub` half is safe to share; the *build* still does not commit it — it is injected at build time. |

### The private key MUST NOT be committed, and MUST NOT be lost

- **Committed or leaked** → anybody can produce an artifact that passes
  verification and gets installed as HARU on every machine that checks for
  updates. That is remote code execution on the user base.
- **Lost** → every HARU install already on disk can never be updated again. They
  will keep working, but there is no way to ship them a fix; you would have to
  change `identifier` and treat it as a new app.

Back it up somewhere offline and independent of this machine, together with the
`.key.pub` file. Do not put it in a shared vault, a CI secret you have not
audited, or an issue.

`.gitignore` (repo root) now carries:

```gitignore
# --- Tauri updater signing material ---
*.key
.tauri/
```

If a `*.key` file ever shows up in `git status`, delete it, then
`git rm --cached` it, and rotate the keypair — see below.

---

## 3. Generate or rotate the keypair

### First time

The release script does this for you. Just run it; it generates on first use:

```powershell
pwsh -NoProfile -File scripts/build-release.ps1
```

Equivalent by hand:

```powershell
cd apps/desktop
npm run tauri signer generate -- -w "$HOME\.tauri\haru-updater.key"
```

The script passes `--ci`, which makes the key passwordless. If you want a
password, omit `--ci` when generating and export
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` before building — the script only sets that
variable when it is not already present.

### Rotating

Rotating means **new keypair, new binary, and old binaries can never update
again.** HARU ships no key-id indirection, so there is no overlap window.

1. Generate a **new** pair under a **new** path. Never overwrite the live key:
   ```powershell
   pwsh -NoProfile -Command '& ".\apps\desktop\node_modules\.bin\tauri.cmd" signer generate --ci -w "$HOME\.tauri\haru-updater-2027.key"'
   ```
2. Point exactly one release build at it:
   ```powershell
   $env:HARU_UPDATER_KEY = "$HOME\.tauri\haru-updater-2027.key"
   pwsh -NoProfile -File scripts/build-release.ps1
   ```
3. Publish that release. Everyone on the *previous* build is now permanently
   frozen, so do this as part of a release you expect people to install.
4. Move the retired key to offline storage. Do not delete it until you are sure
   you will not roll back to the old build.

If a key is *exposed* rather than rotated deliberately: rotate immediately, and
assume every build signed with it is compromised — you cannot retract it.

---

## 4. Cutting a release the updater can actually serve

```powershell
# 1. bump apps/desktop/src-tauri/tauri.conf.json "version" (e.g. 0.1.0 -> 0.2.0)
# 2. optional: write RELEASE_NOTES.md in the repo root
pwsh -NoProfile -File scripts/build-release.ps1
```

The script, in order:

| # | Step | What it does |
|---|---|---|
| 1 | `frontend: install deps` | skips if `node_modules` exists |
| 2 | `frontend: npm run build` | `tsc && vite build` |
| 3 | `updater: signing keypair` | generates `haru-updater.key` if absent, reads `haru-updater.key.pub`, writes `target/tauri-updater-pubkey.json`, exports `TAURI_SIGNING_PRIVATE_KEY` plus an empty password |
| 4 | `backend: cargo build --release` | warms the cargo cache |
| 5 | `bundle: tauri build --config target/tauri-updater-pubkey.json` | merges the real pubkey, recompiles the crate with `TAURI_CONFIG` set, bundles **and signs** |
| 6 | `artifacts: copy + checksums` | `haru_<version>_x64-setup.exe` → `dist-release/`, plus `CHECKSUMS.txt` |
| 7 | `updater: latest.json` | asserts a signed NSIS artifact exists, copies it and its `.sig` to `dist-release/updater/`, writes `dist-release/latest.json` |

Step 7 is HARU-specific: the Tauri CLI signs the updater bundles but does **not**
write `latest.json` — that logic ships in `tauri-action`, which this repo does not
use. The script builds the manifest itself and **throws** if the artifact or its
signature is missing, because a silently absent manifest is the most expensive
failure mode here. That guard is not theoretical: it is what caught the
v2-vs-`v1Compatible` artifact shape the first time the pipeline ran.

Then publish:

```powershell
$version = '0.2.0'   # must equal tauri.conf.json "version"

git tag -a "v$version" -m "HARU $version"
git push origin "v$version"

gh release create "v$version" `
  "dist-release/updater/haru_${version}_x64-setup.exe" `
  "dist-release/CHECKSUMS.txt" `
  "dist-release/latest.json" `
  --title "HARU $version" `
  --notes-file RELEASE_NOTES.md
```

In v2 mode the updater payload **is** the normal installer, so the single asset
in `dist-release/updater/` doubles as the manual download, and
`dist-release/haru_<version>_x64-setup.exe` is a byte-identical copy. The `.sig`
does **not** need uploading: its contents are already inside `latest.json`.

The `url` inside the manifest points at
`https://github.com/Aethlon/Aleph/releases/download/v<version>/haru_<version>_x64-setup.exe`,
so that exact asset name must exist on the release.

### Rules that are easy to get wrong

- **The asset filename in `latest.json` must match the uploaded asset exactly.**
  The script derives both from `$version`, so keep them in sync.
- **Do not mark the release as a prerelease.** The endpoint is
  `https://github.com/Aethlon/Aleph/releases/latest/download/latest.json`, and
  GitHub's `/releases/latest` **excludes drafts and prereleases**. A prerelease is
  invisible to every installed HARU.
- **Do not overwrite `latest.json` on an old release.** Clients fetch
  `/latest/download/latest.json`, so only the newest published release's copy is
  ever read.
- **Keep the endpoint HTTPS.** `tauri-plugin-updater` refuses non-HTTPS endpoints
  in release builds unless `dangerousInsecureTransportProtocol` is set, and you
  should not set it.
- **Bump `version` before building.** The updater's semver comparison against
  `latest.json`'s `version` is the entire "is this newer?" decision. A rebuild of
  the same version serves no update.
- **Keep the key.** See [the keys](#2-the-keys).

### Release notes and forced updates

`latest.json`'s `notes` becomes `Update.body`, and `UpdateChecker` renders it
verbatim. `scripts/build-release.ps1` sources it from `RELEASE_NOTES.md` in the
repo root, falling back to `HARU <config>`.

**To force an update**, start that file with the marker `[FORCE_UPDATE]`.
`apps/desktop/src-tauri/src/updater.rs` strips the marker and sets `forceUpdate: true`, which is
what `ForceUpdateOverlay` keys off. Caveat: the marker only changes behaviour
once that overlay is actually mounted — see [Known gaps](#7-known-gaps).

---

## 5. Testing it locally

**A dev build cannot test the updater, by design.** `tauri dev` compiles with the
pubkey from `tauri.conf.json` (empty), and `lib/updater.ts` short-circuits on
`import.meta.env.DEV`, so the UI says "updates are not configured in this build"
without touching the network. That is the honest answer for a build with no key,
and testing it as though it were configured would only exercise the error path.

What you *can* test in a dev build:

```powershell
cd apps/desktop
npx vitest run src/lib/__tests__/updater.test.ts   # dev guard + command names
npm run test                                        # full suite
```

To exercise the real path you need a release build plus a published release:

1. `pwsh -NoProfile -File scripts/build-release.ps1`, then install the produced
   `dist-release/haru_<version>_x64-setup.exe`.
2. Cut and publish a **second** release with a higher `version`, uploading the
   updater asset and `latest.json` as above.
3. In the installed HARU, open the version menu. It should show the new version
   with an **Install update** button. The progress bar advances from
   `haru:update-progress`, then HARU exits and comes back on the new build.

### Verify a release before you ship it

```powershell
# The manifest the endpoint actually serves. This is the real check.
irm 'https://github.com/Aethlon/Aleph/releases/latest/download/latest.json' |
  ConvertFrom-Json |
  Select-Object version, pub_date, @{n='platforms';e={$_.platforms.PSObject.Properties.Name -join ','}}

# The asset the manifest points at must exist and match byte for byte.
$manifest = irm 'https://github.com/Aethlon/Aleph/releases/latest/download/latest.json'
$entry = $manifest.platforms.'windows-x86_64'
$tmp = New-TemporaryFile
Invoke-WebRequest $entry.url -OutFile $tmp
(Get-FileHash $tmp.FullName -Algorithm SHA256).Hash
```

Checklist:

- [ ] `version` in the manifest is the version you just built, and is higher than
      the version installed on the test machine.
- [ ] `platforms` contains `windows-x86_64`. Validate *all* entries — Tauri
      rejects the whole document if any one is incomplete.
- [ ] `signature` is the full base64 minisign signature, **not** a URL or a path.
- [ ] `url` returns 200 and the bytes hash-match what you uploaded.
- [ ] `plugins.updater.pubkey` compiled into the shipped binary matches the
      `*.key.pub` of the key you signed with.

That last one is worth stating plainly: **nothing in the client-side flow can
detect a key mismatch early.** Verification happens during download, so a
mismatched key looks exactly like a corrupted download. The CLI does warn at
build time (`The updater secret key ... does not match the public key`) — treat
that line as fatal.

---

## 6. Failure modes and what each looks like

| What went wrong | Where it shows up |
|---|---|
| Build made without `scripts/build-release.ps1`, so the pubkey is empty | Title bar menu: "Updates unavailable" / "Updates are not configured in this build", with the backend's reason. `installUpdate` refuses in a dev build. Nothing hits the network. |
| `tauri build` run directly with `createUpdaterArtifacts: true` and an empty `pubkey` | Build fails immediately: `failed to decode pubkey`. Loud, not silent. This is exactly why the script injects the key before bundling. |
| Private key lost, or `TAURI_SIGNING_PRIVATE_KEY` unset | Build fails: `A public key has been found, but no private key...` |
| Key rotated without shipping a new build | Verification fails partway through the install — indistinguishable from a corrupt download. |
| `latest.json` not uploaded, or uploaded to a prerelease | The check returns "no update", i.e. silently identical to "you are up to date". Use the `irm` commands in §5. |
| Manifest `version` lower than or equal to the installed version | The check returns "no update". |
| Manifest `platforms` missing the running target, or any entry incomplete | The check errors. Tauri validates the whole document before comparing versions. |
| Endpoint unreachable / offline / DNS failure | The check errors and the menu shows the message. |
| Download interrupted | The install aborts with a network error, nothing is executed, and the banner stays dismissible. |
| Signature mismatch (wrong key, tampered artifact) | Verification fails; the artifact is discarded and **never** run. |
| Windows installer cannot self-elevate | This is why HARU uses `installMode: "passive"`. `quiet` cannot request admin rights, so per-machine installs would silently fail. |
| The NSIS installer appears to do nothing | Expected on Windows: the installer quits HARU itself. That is an installer limitation, not a HARU bug. `passive` shows a small progress window. |

---

## 7. Known gaps

These are real and deliberate. None of them is a crash.

1. **`UpdateBanner` and `ForceUpdateOverlay` are not mounted.** Neither is
   rendered anywhere in the tree — only `UpdateChecker`, in
   `layouts/workspace/TitleBar.tsx`, is. Both compile and are wired to the same
   command surface, but mounting them means editing a layout, which was out of
   scope. Until then the title-bar menu is the only surface, and
   `uiStore.updateAvailable` / `forceUpdateVersion` are never set by anything, so
   the `[FORCE_UPDATE]` marker currently changes only the returned metadata, not
   behaviour.
2. **`store/appStore.checkForUpdates` is a stub** — `await new Promise(r =>
   setTimeout(r, 1500))` and nothing else. It lives in `apps/desktop/src/store/**`,
   which was out of scope. Nothing in the updater components calls it.
3. **No periodic or background check.** Checks happen when the user opens the
   version menu. A mounted `UpdateBanner` would want a check on app start.
4. **`bundle.targets` is `"all"`, so MSI is bundled but never published** for
   updates (see §1). Narrowing it to `["nsis"]` would cut build time
   meaningfully — out of scope here.
5. **Key rotation has no overlap window** (§3).
6. **`updater:default` is granted in `capabilities/default.json` but unused by
   the shipped UI**, which calls the app's own commands instead. The grant is what
   makes the plugin's `plugin:updater|*` commands available if anyone wires the
   JS path; drop it if that never happens.

## 8. File map

| Path | Role |
|---|---|
| `apps/desktop/src-tauri/src/updater.rs` | The four commands, the `PendingUpdate` state, the `configured` gate. |
| `apps/desktop/src-tauri/src/lib.rs` | Registers the plugin, the state, and the four commands. |
| `apps/desktop/src-tauri/tauri.conf.json` | `bundle.createUpdaterArtifacts`, `plugins.updater` (endpoint plus an empty `pubkey`). |
| `apps/desktop/src-tauri/capabilities/default.json` | `process:allow-restart`, `updater:default`. |
| `apps/desktop/src-tauri/Cargo.toml` | `tauri-plugin-updater = "=2.12.0"`. |
| `apps/desktop/src/lib/updater.ts` | `updaterStatus`, `checkForUpdates`, `installUpdate`, the `import.meta.env.DEV` guard. |
| `apps/desktop/src/components/UpdateChecker.tsx` | The mounted surface. |
| `apps/desktop/src/components/UpdateBanner.tsx` | Store-driven banner. Not mounted (§7.1). |
| `apps/desktop/src/components/ForceUpdateOverlay.tsx` | `[FORCE_UPDATE]` overlay. Not mounted (§7.1). |
| `apps/desktop/src/lib/__tests__/updater.test.ts` | Asserts the command names against `apps/desktop/src-tauri/src/lib.rs`. |
| `scripts/build-release.ps1` | Keypair, pubkey injection, signing, `latest.json`. |