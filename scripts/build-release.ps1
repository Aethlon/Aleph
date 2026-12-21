# HARU release build script.
#
# Full pipeline: frontend deps -> frontend build -> cargo release build ->
# updater signing keypair -> tauri bundle (NSIS) -> collect artifacts into
# dist-release/ + SHA256 sums -> write latest.json for the updater manifest.
#
# Usage:
#   pwsh scripts/build-release.ps1                  # release
#   pwsh scripts/build-release.ps1 -Configuration debug
#
# Requires: node/npm, rust/cargo on PATH. The Tauri CLI is used from
# apps/desktop/node_modules (@tauri-apps/cli devDependency).
#
# MUST be run with pwsh (PowerShell 7+). This file is UTF-8 without a BOM and
# uses no PS 5.1-safe constructs.
#
# Updater signing:
#   * The minisign PRIVATE key lives at $env:HARU_UPDATER_KEY, defaulting to
#     ~/.tauri/haru-updater.key. It is generated on first run and must be backed
#     up OFFLINE - lose it and you can never update users who already run the
#     app. `.gitignore` excludes `*.key`, and nothing in this script ever prints
#     the key itself, only the public half.
#   * `apps/desktop/src-tauri/tauri.conf.json` ships `plugins.updater.pubkey` empty on purpose:
#     a dev build then honestly reports "updates are not configured in this
#     build" instead of failing signature verification at download time. The
#     public key is merged in for this build only, via `tauri build --config`,
#     which is also what makes `tauri-build` recompile the crate with the key
#     embedded (it declares `rerun-if-env-changed=TAURI_CONFIG`).

[CmdletBinding()]
param(
    [ValidateSet('release', 'debug')]
    [string]$Configuration = 'release',
    # A release must be reproducible from the recorded commit. A dirty tree -
    # including a dirty submodule, which `git status --porcelain` reports as
    # ` m <path>` - silently changes what gets built. The mermaid renderer
    # working tree was once lossily rewritten and ended up in an installer; this
    # guard makes that a stopped build instead. Opt out for a local smoke build.
    [switch]$AllowDirty
)

$ErrorActionPreference = 'Stop'

$Root       = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Frontend   = Join-Path $Root 'apps/desktop'
$Backend    = Join-Path $Root 'apps/desktop/src-tauri'
$TauriCli   = Join-Path $Frontend 'node_modules\.bin\tauri.cmd'
$DistDir    = Join-Path $Root 'dist-release'

# Set by the 'updater: signing keypair' step, consumed by the bundle step.
$script:UpdaterConfigOverride = $null
$script:UpdaterAssetUrl       = $null
$script:UpdaterAssetName      = $null
$script:UpdaterKeyPath        = if ($env:HARU_UPDATER_KEY) { $env:HARU_UPDATER_KEY } else { Join-Path $HOME '.tauri\haru-updater.key' }

$script:StepIndex = 0

function Invoke-Step {
    param([string]$Name, [scriptblock]$Action)
    $script:StepIndex++
    Write-Host ""
    Write-Host ("==> [{0}] {1}" -f $script:StepIndex, $Name) -ForegroundColor Cyan
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    & $Action
    $sw.Stop()
    Write-Host ("==> done in {0:mm\:ss\.fff}" -f $sw.Elapsed) -ForegroundColor Green
}

function Get-UpdaterPlatformKey {
    # The manifest key must match `tauri_plugin_updater`'s `{{target}}-{{arch}}`.
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    switch ($arch) {
        'AMD64' { return 'windows-x86_64' }
        'ARM64' { return 'windows-aarch64' }
        default { throw "unsupported processor architecture '$arch' for the updater manifest" }
    }
}

function Get-UpdaterReleaseNotes {
    $notesFile = Join-Path $Root 'RELEASE_NOTES.md'
    if (Test-Path -LiteralPath $notesFile) {
        # Explicit UTF-8: the notes are user-visible Markdown with typographic
        # quotes. The host PowerShell's default decode is ANSI on 5.1, which
        # turns those into 'â€œ' before they ever reach the manifest.
        return [System.IO.File]::ReadAllText($notesFile, [System.Text.Encoding]::UTF8).Trim()
    }
    return ("HARU {0}" -f $Configuration)
}

# ── Preflight ────────────────────────────────────────────────────────────────
# A release must be reproducible from the recorded commit. `git status
# --porcelain` includes a dirty submodule (` m <path>`), which is exactly how a
# lossily rewritten mermaid renderer working tree once reached an installer.
if (-not $AllowDirty) {
    $dirty = @(& git -C $Root status --porcelain --untracked-files=no)
    if ($LASTEXITCODE -ne 0) { throw "git status failed in '$Root'" }
    if ($dirty.Count -gt 0) {
        throw ("working tree is dirty; commit or stash before a release build:`n{0}`n(pass -AllowDirty to override)" -f ($dirty -join "`n"))
    }
}
if (-not (Get-Command npm -ErrorAction SilentlyContinue)) { throw "npm not found on PATH" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "cargo not found on PATH" }
if (-not (Test-Path -LiteralPath $TauriCli)) {
    throw ("Tauri CLI not found at '{0}' — run 'npm install' in apps/desktop/ first" -f $TauriCli)
}
if (-not (Test-Path -LiteralPath (Join-Path $Backend 'tauri.conf.json'))) {
    throw "apps/desktop/src-tauri/tauri.conf.json not found — unexpected repo layout"
}

Write-Host "HARU release build ($Configuration)" -ForegroundColor White
Write-Host "root: $Root"

# ── 1. Frontend dependencies ────────────────────────────────────────────────
Invoke-Step 'desktop: install deps' {
    if (Test-Path -LiteralPath (Join-Path $Frontend 'node_modules')) {
        Write-Host "node_modules present — skipping install"
    } else {
        npm --prefix $Frontend install --no-audit --no-fund
        if ($LASTEXITCODE -ne 0) { throw "npm install failed ($LASTEXITCODE)" }
    }
} 

# ── 2. Frontend production build ────────────────────────────────────────────
Invoke-Step 'desktop: npm run build' {
    Push-Location $Frontend
    try {
        npm run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed ($LASTEXITCODE)" }
    } finally { Pop-Location }
}

# ── 3. Updater signing keypair ─────────────────────────────────────────────
Invoke-Step 'updater: signing keypair' {
    $keyPath = $script:UpdaterKeyPath
    $keyDir = Split-Path -Parent $keyPath
    if ($keyDir -and -not (Test-Path -LiteralPath $keyDir)) {
        New-Item -ItemType Directory -Force -Path $keyDir | Out-Null
    }

    if (-not (Test-Path -LiteralPath $keyPath)) {
        Write-Host "no signing key at '$keyPath' - generating one (minisign, empty password)"
        & $TauriCli signer generate --ci -w $keyPath
        if ($LASTEXITCODE -ne 0) { throw "tauri signer generate failed ($LASTEXITCODE)" }
        Write-Host "generated: back '$keyPath' up somewhere offline before you publish a release"
    }

    $pubPath = "$keyPath.pub"
    if (-not (Test-Path -LiteralPath $pubPath)) {
        throw ("public key '{0}' is missing - delete the keypair and re-run to regenerate it" -f $pubPath)
    }
    $pubkey = (Get-Content -LiteralPath $pubPath -Raw).Trim()
    if (-not $pubkey) { throw "public key '{0}' is empty" -f $pubPath }

    # The plugin base64-decodes `plugins.updater.pubkey` at download time, so
    # the compiled-in value must be the literal key - a file path is not
    # accepted there (the Tauri CLI tolerates a path for its own signing check,
    # but the app would fail every signature verification). Merge it in for
    # this build only.
    $overridePath = Join-Path (Join-Path $Root 'target') 'tauri-updater-pubkey.json'
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $overridePath) | Out-Null
    @{ plugins = @{ updater = @{ pubkey = $pubkey } } } |
        ConvertTo-Json -Depth 5 |
        Set-Content -LiteralPath $overridePath -Encoding ascii
    $script:UpdaterConfigOverride = $overridePath

    # A path (not the key itself) keeps the secret out of the process table and
    # out of this script's output. The empty password matches the keypair the
    # `signer generate --ci` above produces; PS 7 sets it to '' rather than
    # removing the variable, which is what the CLI checks for.
    $env:TAURI_SIGNING_PRIVATE_KEY = $keyPath
    if (-not (Test-Path -LiteralPath 'Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD')) {
        $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''
    }

    Write-Host "  key:    $keyPath (git-ignored)"
    Write-Host "  pubkey: $pubkey"
}

# ── 4. Rust release build (warms the cargo cache the bundler reuses) ───────
Invoke-Step "rust: cargo build ($Configuration)" {
    Push-Location $Backend
    try {
        if ($Configuration -eq 'release') {
            cargo build --release
            cargo build --release -p haru-telemetry --bin haru-telemetry
            cargo build --release -p haru-cli --bin haru-cli
            cargo build --release -p haru-server --bin haru-server
        } else {
            cargo build
            cargo build -p haru-telemetry --bin haru-telemetry
            cargo build -p haru-cli --bin haru-cli
            cargo build -p haru-server --bin haru-server
        }
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally { Pop-Location }
}

# ── 5. Tauri bundle (runs beforeBuildCommand + cargo again, then NSIS) ──────
Invoke-Step 'bundle: tauri build' {
    Push-Location $Backend   # tauri.conf.json lives here; beforeBuildCommand runs in the frontend package (..)
    try {
        $bundleArgs = @('build')
        if ($Configuration -ne 'release') { $bundleArgs += '--debug' }
        # TAURI_CONFIG is set from the merged config, and tauri-build declares
        # `rerun-if-env-changed=TAURI_CONFIG`, so the crate is recompiled with
        # the public key embedded rather than reusing the step-4 artifact.
        if ($script:UpdaterConfigOverride) {
            $bundleArgs += @('--config', $script:UpdaterConfigOverride)
        }
        & $TauriCli @bundleArgs
        if ($LASTEXITCODE -ne 0) { throw "tauri build failed ($LASTEXITCODE)" }
    } finally { Pop-Location }
}

# ── 6. Collect artifacts + checksums ────────────────────────────────────────
Invoke-Step 'artifacts: copy + checksums' {
    $conf = Get-Content -LiteralPath (Join-Path $Backend 'tauri.conf.json') -Raw | ConvertFrom-Json
    $version = $conf.version

    $targetProfile = if ($Configuration -eq 'release') { 'release' } else { 'debug' }
    $nsisDir = Join-Path $Root "target\$targetProfile\bundle\nsis"
    if (-not (Test-Path -LiteralPath $nsisDir)) {
        throw ("NSIS bundle directory not found: {0}" -f $nsisDir)
    }

    $setups = Get-ChildItem -LiteralPath $nsisDir -Filter '*-setup.exe' -File
    if (-not $setups) { throw "no *-setup.exe produced in $nsisDir" }

    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
    $checksumLines = @()

    foreach ($exe in $setups) {
        $destName = "haru_${version}_x64-setup.exe"
        $dest = Join-Path $DistDir $destName
        Copy-Item -LiteralPath $exe.FullName -Destination $dest -Force
        $hash = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash
        $checksumLines += "$hash  $destName"
        $sizeMb = [math]::Round((Get-Item -LiteralPath $dest).Length / 1MB, 2)
        Write-Host ("  {0}  ({1} MB)" -f $destName, $sizeMb)
        Write-Host ("  sha256: {0}" -f $hash)
    }

    # The telemetry CLI is a supported terminal surface, not an internal tool:
    # ship the binary next to the installer so a user can run it without cargo.
    $cli = Join-Path $Root "target\$targetProfile\haru-telemetry.exe"
    if (-not (Test-Path -LiteralPath $cli)) {
        throw "haru-telemetry.exe was not built at $cli"
    }
    Copy-Item -LiteralPath $cli -Destination (Join-Path $DistDir 'haru-telemetry.exe') -Force
    $cliHash = (Get-FileHash -LiteralPath (Join-Path $DistDir 'haru-telemetry.exe') -Algorithm SHA256).Hash
    $checksumLines += "$cliHash  haru-telemetry.exe"
    Write-Host ("  haru-telemetry.exe  sha256: {0}" -f $cliHash)

    # The agent CLI + headless server. `haru.cmd` makes the binary callable as
    # `haru` without renaming it over the desktop executable.
    foreach ($binary in @('haru-cli.exe', 'haru-server.exe')) {
        $source = Join-Path $Root "target\$targetProfile\$binary"
        if (-not (Test-Path -LiteralPath $source)) {
            throw "$binary was not built at $source"
        }
        Copy-Item -LiteralPath $source -Destination (Join-Path $DistDir $binary) -Force
        $hash = (Get-FileHash -LiteralPath (Join-Path $DistDir $binary) -Algorithm SHA256).Hash
        $checksumLines += "$hash  $binary"
        Write-Host ("  {0}  sha256: {1}" -f $binary, $hash)
    }
    $shim = "@echo off`r`n`"%~dp0haru-cli.exe`" %*`r`n"
    Set-Content -LiteralPath (Join-Path $DistDir 'haru.cmd') -Value $shim -Encoding ascii
    Write-Host "  haru.cmd (CLI shim)"

    Set-Content -LiteralPath (Join-Path $DistDir 'CHECKSUMS.txt') -Value $checksumLines -Encoding ascii
    Write-Host "wrote $(Join-Path $DistDir 'CHECKSUMS.txt')"
}

# ── 7. Updater manifest ────────────────────────────────────────────────────
# The Tauri CLI signs the updater bundles but does NOT write latest.json (that
# ships in tauri-action, which HARU does not use), so it is built here.
#
# `createUpdaterArtifacts: true` is v2 mode: tauri-bundler signs the installers
# themselves (`*-setup.exe.sig`, `*.msi.sig`). The `"v1Compatible"` string value
# would instead emit zipped bundles (`*.nsis.zip`); both shapes are accepted
# below so flipping the flag does not silently break publishing.
#
# NSIS rather than MSI on purpose: both install flavours are bundled, but the
# manifest has one `windows-x86_64` entry. The plugin picks MSI vs NSIS by
# sniffing the downloaded bytes (`extract_exe` / `extract_zip`), so only one of
# the two can be served under that key.
Invoke-Step 'updater: latest.json' {
    $conf = Get-Content -LiteralPath (Join-Path $Backend 'tauri.conf.json') -Raw | ConvertFrom-Json
    $version = $conf.version
    $targetProfile = if ($Configuration -eq 'release') { 'release' } else { 'debug' }
    $nsisDir = Join-Path $Root "target\$targetProfile\bundle\nsis"

    if (-not (Test-Path -LiteralPath $nsisDir)) {
        throw ("NSIS bundle directory not found: {0}" -f $nsisDir)
    }

    # v2 shape first (the raw installer next to its own signature), then the
    # v1Compatible shape.
    $setup = Get-ChildItem -LiteralPath $nsisDir -Filter '*-setup.exe' -File |
        Where-Object { Test-Path -LiteralPath "$($_.FullName).sig" } |
        Select-Object -First 1
    $source = if ($setup) { $setup.FullName } else {
        $zip = Get-ChildItem -LiteralPath $nsisDir -Filter '*.zip' -File |
            Where-Object { Test-Path -LiteralPath "$($_.FullName).sig" } |
            Select-Object -First 1
        if ($zip) { $zip.FullName } else { $null }
    }
    if (-not $source) {
        throw ("no signed NSIS updater artifact in {0} - did `createUpdaterArtifacts` survive the --config merge, and is TAURI_SIGNING_PRIVATE_KEY set?" -f $nsisDir)
    }

    $signature = (Get-Content -LiteralPath "$source.sig" -Raw).Trim()
    if (-not $signature) { throw "signature '$source.sig' is empty" }

    $assetName = "haru_${version}_x64-setup.exe"
    if ($source -like '*.zip') { $assetName = "haru_${version}_x64-setup.zip" }

    $updaterDir = Join-Path $DistDir 'updater'
    New-Item -ItemType Directory -Force -Path $updaterDir | Out-Null
    Copy-Item -LiteralPath $source -Destination (Join-Path $updaterDir $assetName) -Force
    Copy-Item -LiteralPath "$source.sig" -Destination (Join-Path $updaterDir "$assetName.sig") -Force

    $platformKey = Get-UpdaterPlatformKey
    $script:UpdaterAssetName = $assetName
    $script:UpdaterAssetUrl = "https://github.com/Aethlon/Aleph/releases/download/v$version/$assetName"

    $manifest = [ordered]@{
        version  = $version
        notes    = Get-UpdaterReleaseNotes
        pub_date = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        platforms = [ordered]@{
            $platformKey = [ordered]@{
                signature = $signature
                url       = $script:UpdaterAssetUrl
            }
        }
    }
    $manifestPath = Join-Path $DistDir 'latest.json'
    # UTF-8 without BOM, explicitly: the updater parses this with serde_json, and
    # a BOM at byte 0 is a parse error. `-Encoding utf8` is BOM-less on pwsh 7
    # but BOM-ful on Windows PowerShell 5.1, so write through .NET instead.
    $manifestJson = $manifest | ConvertTo-Json -Depth 6
    [System.IO.File]::WriteAllText(
        $manifestPath,
        $manifestJson,
        (New-Object System.Text.UTF8Encoding($false))
    )

    Write-Host ("  artifact     : {0}" -f (Split-Path -Leaf $source))
    Write-Host ("  platform key : {0}" -f $platformKey)
    Write-Host ("  asset        : {0}" -f $assetName)
    Write-Host ("  signature    : {0} base64 chars" -f $signature.Length)
    Write-Host ("wrote {0}" -f $manifestPath)
}

Write-Host ""
Write-Host ("All steps completed — artifacts in {0}" -f $DistDir) -ForegroundColor White
Write-Host ""
Write-Host "To publish the update:" -ForegroundColor White
$builtVersion = (Get-Content -LiteralPath (Join-Path $Backend 'tauri.conf.json') -Raw | ConvertFrom-Json).version
Write-Host ("  1. git tag -a v{0} -m <message>; git push origin v{0}" -f $builtVersion, $builtVersion)
Write-Host ("  2. gh release create v{0} dist-release\updater\{1} dist-release\latest.json --title <title> --notes-file RELEASE_NOTES.md" -f $builtVersion, $script:UpdaterAssetName)
Write-Host "  3. publish it - NOT as a prerelease: 'releases/latest' skips drafts and prereleases"
