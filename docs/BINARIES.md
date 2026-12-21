# Portable binaries

HARU ships two portable executables and one platform-bound app:

| Artifact | Crate | Portable? |
|---|---|---|
| `haru` | `crates/haru-cli` | Yes — pure Rust CLI/TUI, no GUI toolkit |
| `haru-server` | `crates/haru-server` | Yes — headless HTTP + SSE daemon, no GUI toolkit |
| desktop app | `apps/desktop` (Tauri) | **No** — links WebView2 (Windows), WebKitGTK (Linux) or WKWebView (macOS) |

`scripts/build-binaries.ps1` packages only the first two. The desktop app is
built by `scripts/build-release.ps1` (Tauri bundle) and is inherently
platform-specific: a Windows installer cannot run on Linux or macOS and vice
versa.

`haru-cli` remains a second bin target in `crates/haru-cli/Cargo.toml` as a
historical alias; `haru` and `haru-cli` compile from the same `src/main.rs`.
`haru-server` is the daemon's only bin.

## Artifact layout

Every build writes one folder per target:

```
dist-binaries/<rust-target-triple>/
    haru(.exe)          # terminal agent
    haru-server(.exe)   # headless daemon
    SHA256SUMS          # "<sha256>  <filename>", two spaces (sha256sum format)
    manifest.json       # name, version, target, host, commit, built_at, per-file bytes + sha256
```

`dist-binaries/` is git-ignored.

## Supported targets

Produced by `.github/workflows/release-binaries.yml`:

| Target | Runner | Notes |
|---|---|---|
| `x86_64-pc-windows-msvc` | windows-latest | Needs the MSVC linker (Visual Studio Build Tools) |
| `x86_64-pc-windows-gnu` | windows-latest | Needs a MinGW-w64 `gcc` |
| `x86_64-unknown-linux-gnu` | ubuntu-latest | Needs `libssl-dev`, `pkg-config` |
| `x86_64-unknown-linux-musl` | ubuntu-latest | Fully static; built in the Alpine Rust container with static OpenSSL |
| `aarch64-apple-darwin` | macos-latest (arm64) | Apple Silicon |
| `x86_64-apple-darwin` | macos-15-intel | Intel macOS; use whatever x64 runner label is available |

macOS binaries can only be produced on macOS runners (Apple linker and SDK),
so they are CI-only from a Windows checkout.

## Build locally

```powershell
# Host target (reads `rustc -vV`), package into dist-binaries/<host>/
pwsh scripts/build-binaries.ps1

# Cross target: requires `rustup target add <triple>` and a linker
pwsh scripts/build-binaries.ps1 -Target x86_64-pc-windows-msvc

# Package an existing build (e.g. one made by `cross`) without re-running cargo
pwsh scripts/build-binaries.ps1 -Target x86_64-unknown-linux-musl -SkipBuild
```

The script always passes an explicit `--target`, so outputs live under
`target/<triple>/release/`. That matters because the desktop app's own bin is
also named `haru`: a plain `cargo build -p haru-cli --bin haru` would write
`target/release/haru.exe` and overwrite the GUI. Do not build the whole
workspace while experimenting with the CLI bin.

Native builds are smoke-checked by the script: each binary is copied to a
fresh temporary directory and run with `--help`. Cross builds skip that check
(the binary cannot execute on the build host).

## Install on PATH

Windows (PowerShell), per user:

```powershell
$dest = "$env:LOCALAPPDATA\HARU\bin"
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item dist-binaries\x86_64-pc-windows-msvc\haru.exe        $dest -Force
Copy-Item dist-binaries\x86_64-pc-windows-msvc\haru-server.exe $dest -Force
# add $dest to the user PATH once
[Environment]::SetEnvironmentVariable(
  'Path',
  [Environment]::GetEnvironmentVariable('Path', 'User') + ";$dest",
  'User')
```

`scripts/install-cli.ps1` does the same for a checkout build (it installs
`haru-cli.exe` plus a `haru.cmd` shim).

Linux / macOS:

```sh
sudo install -m 0755 haru haru-server /usr/local/bin/
```

## Verify checksums

```powershell
Get-FileHash .\haru.exe -Algorithm SHA256
```

```sh
sha256sum -c SHA256SUMS          # Linux
shasum -a 256 -c SHA256SUMS      # macOS
```

`manifest.json` carries the same hashes plus sizes, the source commit and the
build timestamp, for tooling that prefers JSON.

## Runtime requirements

- `haru`: nothing beyond the OS. The musl build is fully static; the glibc
  build needs glibc; Windows needs the usual system DLLs; macOS uses system
  frameworks.
- `haru-server`: the same, plus `git` on the host for checkpoints and diffs of
  the repositories it works on. Provider keys and the API token come from the
  environment (`HARU_PROVIDER_KEY`, `HARU_API_TOKEN`, …); see
  `docs/HEADLESS_AGENTS.md`.
- Both read/write `~/.haru/` (config, telemetry, daemon discovery) and use the
  project directory they are pointed at.

## Current limitation

`haru` is a **client**, not a self-contained agent yet: it discovers the
desktop daemon through `~/.haru/daemon.json`, can target a headless
`haru-server` (`--server <url> --token <token>`), or spawns a local
`haru-server` subprocess when neither answers. The standalone-runtime
extraction (the harness kernel running in-process inside `haru`) is planned,
not landed; see `docs/CLI.md`, `docs/AGENT_RUNTIME_PLAN.md` and
`docs/HEADLESS_AGENTS.md` for the honest status. `haru --demo` works fully
offline; `haru-server` is standalone today.

## Release process

1. Bump the version in the crate manifests (`crates/haru-cli`, `crates/haru-server`).
2. Tag and push: `git tag v0.1.0; git push origin v0.1.0`.
3. `Release binaries` builds the matrix above, uploads one artifact per target,
   and attaches every `dist-binaries/<target>/` folder (binaries, `SHA256SUMS`,
   `manifest.json`) to the GitHub release.
4. Running the workflow manually (`workflow_dispatch`) produces the same
   artifacts without creating a release.
5. For a local drop, run `scripts/build-binaries.ps1` and take the folder from
   `dist-binaries/`.
