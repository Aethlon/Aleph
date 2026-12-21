# Desktop installers (CD, unsigned installs, sizes)

The desktop app ships through **`.github/workflows/release-desktop.yml`**.

## Build flavors

The default flavor is **ADE-only** — the Agent Desktop Experience
(`agent.html` + the Crew window) with **no IDE, no Monaco editor and no VANTA
viewer**. It is built with `apps/desktop/src-tauri/tauri.ade.conf.json`, which
runs `npm run build:ade` (Vite `--mode ade`, output `dist-ade/`) and embeds that
smaller frontend. `vite build --mode ade` statically eliminates every
`import.meta.env.MODE === 'ade'` branch, so Monaco (and its workers) never enter
the ADE bundle at all — the "Open IDE" actions in the ADE surface show an
informational notice instead of opening a missing window.

| Flavor | Frontend | Entries | Notes |
| --- | --- | --- | --- |
| ADE-only (default) | `dist-ade/` (~25 MB) | `agent.html`, `crew.html` | what tags release |
| Full app | `dist/` (~40 MB) | `+ index.html`, `vanta-viewer.html` | manual dispatch with *Include the IDE* |

Local ADE build: `npm run tauri:ade` (from `apps/desktop`).

| Platform | Runner | Installers |
| --- | --- | --- |
| `windows-x64` | `windows-latest` | NSIS setup `.exe` (+ `.msi`) |
| `macos-arm64` | `macos-latest` | `.dmg` (Apple Silicon) |
| `macos-x64` | `macos-15-intel` | `.dmg` (Intel) |
| `linux-x64` | `ubuntu-latest` | `.deb`, `.rpm`, `.AppImage` |

Trigger it by pushing a version tag (`git tag v0.1.0 && git push origin v0.1.0`) or run
**Actions → Release desktop installers → Run workflow** to build workflow artifacts without
creating a release. On a `v*` tag the workflow creates the GitHub Release, attaches every
installer under `release-assets/<platform>/` and writes `SHA256SUMS.txt`.

Updater artifacts (`createUpdaterArtifacts`) are disabled in CI unless the
`TAURI_SIGNING_PRIVATE_KEY` secret is configured; the ADE flavor disables them outright.
The signed-updater release pipeline for the full app remains `scripts/build-release.ps1`.

Portable CLI/server binaries (`haru`, `haru-server`) are built separately by
`.github/workflows/release-binaries.yml`.

## Installing unsigned builds

Installers are **not code-signed** until signing certificates are configured (see below).
The OS will warn on first launch — this is expected for a preview build.

### Windows (`.exe` / `.msi`)

**SmartScreen prompt (“Windows protected your PC”)**

1. Click **More info**.
2. Click **Run anyway**.

**File blocked by “Mark of the Web”**

- Right-click the installer → **Properties** → tick **Unblock** → **OK**.
- Or in PowerShell: `Unblock-File .\haru_0.1.0_x64-setup.exe`.

**MSI**: `msiexec /i haru_0.1.0_x64_en-US.msi` (same More info → Run anyway prompt).

**Windows Defender / antivirus** may quarantine an unsigned, newly released binary. Verify the
download against `SHA256SUMS.txt` (`Get-FileHash .\haru_0.1.0_x64-setup.exe -Algorithm SHA256`),
then allow it in Windows Security → Virus & threat protection → Manage settings → Exclusions.

### macOS (`.dmg` / `.app`)

**Gatekeeper (“Apple cannot check it for malicious software”)**

1. Right-click the app → **Open** → **Open** again.
2. Or **System Settings → Privacy & Security** → scroll down → **Open Anyway** (macOS 15+).

**Removing the quarantine flag manually**

```bash
# after copying the app to /Applications
xattr -dr com.apple.quarantine /Applications/haru.app
# or for the downloaded .dmg
xattr -d com.apple.quarantine ~/Downloads/haru_0.1.0_aarch64.dmg
```

**If the app is “damaged”** it is still the quarantine flag, not corruption:

```bash
xattr -cr /Applications/haru.app
```

## Removing the warnings for everyone (recommended before public launch)

| Platform | Requirement | What it removes |
| --- | --- | --- |
| Windows | Authenticode code-signing certificate (OV or EV) from a CA; set `TAURI_SIGNING_*` / certificate thumbprint for Tauri, or `signtool` in CI | SmartScreen “unknown publisher” warning (reputation builds with downloads) |
| macOS | Apple Developer Program ($99/yr): **Developer ID Application** certificate + **notarization** (`xcrun notarytool` / Tauri `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`) | Gatekeeper “unidentified developer” block |

The workflow already forwards those Apple secrets to `tauri build` when present in the
repository settings; without them the build succeeds and produces unsigned installers.

## Release binary sizes (measured)

Windows desktop GUI, **ADE-only** flavor (no IDE / Monaco / VANTA viewer, frontend
`dist-ade` ~25 MB) built with the release profile (`strip = "symbols"`,
`lto = "thin"`, `codegen-units = 1`), measured 2026-12-21:

| Artifact | Size |
| --- | --- |
| Windows ADE release binary (`haru.exe`) | **128.5 MB** (was 162 MB for the full 0.1.0 build — −21%) |
| Windows ADE NSIS installer (`haru_0.1.0_x64-setup.exe`) | **37.8 MB** (was 67.1 MB — −44%) |
| Windows ADE MSI (`haru_0.1.0_x64_en-US.msi`) | **48.1 MB** |
| Windows full-app release binary (`haru.exe`, 0.1.0, no strip/LTO, 40 MB frontend) | 162 MB |
| Windows updater copy of the full installer | 67.1 MB |
| Windows portable CLI (`haru-cli.exe` / `haru.exe` from `dist-binaries`) | 10.9 MB (12.8 MB gnu) |
| Windows headless server (`haru-server.exe`) | 12.6 MB (13.7 MB gnu) |
| Telemetry helper (`haru-telemetry.exe`) | 4.1 MB |
| Linux CLI / server (`x86_64-unknown-linux-gnu`) | 10.0 MB / 10.8 MB |
| Linux static CLI / server (`x86_64-unknown-linux-musl`) | 15.7 MB / 16.2 MB |

The 128.5 MB exe breaks down as `.rdata` 71.8 MB (embedded `dist-ade` assets,
tree-sitter grammar tables, static data), `.text` 51.7 MB (Rust code), `.xdata`
3.8 MB and `.pdata` 0.6 MB — no symbol table (the 0.1.0 full build carried a
~29 MB GNU symbol overlay). The debug build (`target/debug/haru.exe`) is
~1.2 GB and is never shipped. macOS `.dmg` and Linux desktop bundles are
produced by CI and are typically 70–110 MB each (Tauri links the system WebView;
the Windows NSIS installer is smaller because WebView2 is bootstrapped).
