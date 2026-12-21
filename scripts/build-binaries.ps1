#requires -Version 5.1
<#
.SYNOPSIS
  Build portable HARU binaries: the terminal CLI (`haru`) and the headless
  server (`haru-server`).

.DESCRIPTION
  Builds both release binaries for one Rust target and packages them into

      dist-binaries/<target>/
          haru(.exe)          terminal agent
          haru-server(.exe)   headless daemon
          SHA256SUMS          sha256sum-compatible checksums
          manifest.json       version, target, commit, sizes and hashes

  The desktop GUI is deliberately NOT part of this pipeline: it is a Tauri app
  that needs WebView2 / WebKitGTK / WKWebView and ships through
  scripts/build-release.ps1, not here.

  Builds always pass an explicit `--target`, so artifacts land under
  `target/<target>/release/` and never collide with the desktop app's own
  `haru` binary in `target/release/`.

.PARAMETER Target
  Rust target triple. Defaults to the host triple (`rustc -vV`). Cross builds
  require the target to be installed (`rustup target add <triple>`) and a
  linker for it.

.PARAMETER SkipBuild
  Package whatever is already in `target/<target>/release/` without invoking
  cargo. Used by CI when a build was done by another tool (e.g. the Alpine
  container for the static musl binaries).

.PARAMETER Locked
  Pass `--locked` to cargo, so a stale Cargo.lock fails instead of silently
  resolving new versions. CI uses this.

.EXAMPLE
  pwsh scripts/build-binaries.ps1

.EXAMPLE
  pwsh scripts/build-binaries.ps1 -Target x86_64-unknown-linux-musl

.EXAMPLE
  # package artifacts built elsewhere (e.g. an Alpine Rust container for musl)
  pwsh scripts/build-binaries.ps1 -Target x86_64-unknown-linux-musl -SkipBuild
#>
[CmdletBinding()]
param(
    [string]$Target = '',
    [switch]$SkipBuild,
    [switch]$Locked
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
if (-not (Test-Path -LiteralPath (Join-Path $Root 'Cargo.toml'))) {
    throw "not a HARU checkout: $Root"
}

# --- Resolve the target ------------------------------------------------------
$rustcInfo = & rustc -vV
if ($LASTEXITCODE -ne 0) { throw 'rustc is not on PATH' }
$HostTriple = (($rustcInfo | Where-Object { $_ -match '^host:\s' } | Select-Object -First 1) -split ':\s+', 2)[1]
if (-not $HostTriple) { throw 'could not read the host triple from rustc -vV' }
if (-not $Target) { $Target = $HostTriple }

if (-not $SkipBuild -and $Target -ne $HostTriple) {
    $installed = @()
    try { $installed = @(& rustup target list --installed 2>$null) } catch { }
    if ($installed -notcontains $Target) {
        throw "target '$Target' is not installed for the active toolchain. Install it with: rustup target add $Target"
    }
}

$IsWindowsTarget = $Target -match 'windows'
$Exe = if ($IsWindowsTarget) { '.exe' } else { '' }

# --- Build ------------------------------------------------------------------
if (-not $SkipBuild) {
    $cargoArgs = @('build', '--release', '--target', $Target)
    if ($Locked) { $cargoArgs += '--locked' }
    Push-Location $Root
    try {
        # `haru` is this package's bin target; selecting the package keeps the
        # desktop app's identical bin name out of the build.
        Write-Host "building haru -> $Target" -ForegroundColor Cyan
        & cargo @cargoArgs -p haru-cli --bin haru
        if ($LASTEXITCODE -ne 0) { throw "cargo build haru failed ($LASTEXITCODE)" }

        Write-Host "building haru-server -> $Target" -ForegroundColor Cyan
        & cargo @cargoArgs -p haru-server --bin haru-server
        if ($LASTEXITCODE -ne 0) { throw "cargo build haru-server failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

# --- Package ----------------------------------------------------------------
$ReleaseDir = Join-Path $Root (Join-Path 'target' (Join-Path $Target 'release'))
$DistDir = Join-Path $Root (Join-Path 'dist-binaries' $Target)
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
Get-ChildItem -LiteralPath $DistDir -File | Remove-Item -Force

$ArtifactNames = @("haru$Exe", "haru-server$Exe")
foreach ($name in $ArtifactNames) {
    $source = Join-Path $ReleaseDir $name
    if (-not (Test-Path -LiteralPath $source)) {
        throw "missing artifact: $source (build it first or drop -SkipBuild)"
    }
    Copy-Item -LiteralPath $source -Destination (Join-Path $DistDir $name) -Force
}

$Files = foreach ($name in ($ArtifactNames | Sort-Object)) {
    $path = Join-Path $DistDir $name
    $item = Get-Item -LiteralPath $path
    [pscustomobject]@{
        name   = $name
        bytes  = $item.Length
        sha256 = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

# sha256sum-compatible: "<hash>  <name>" (two spaces).
$Sums = $Files | ForEach-Object { "$($_.sha256)  $($_.name)" }
Set-Content -LiteralPath (Join-Path $DistDir 'SHA256SUMS') -Value $Sums -Encoding ascii

$VersionLine = Select-String -Path (Join-Path $Root 'crates/haru-cli/Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1
$Version = if ($VersionLine) { $VersionLine.Matches[0].Groups[1].Value } else { 'unknown' }
$Commit = ''
try {
    $Commit = (& git -C $Root rev-parse --short HEAD 2>$null)
} catch { }
$Manifest = [ordered]@{
    name     = 'haru'
    version  = $Version
    target   = $Target
    host     = $HostTriple
    commit   = "$Commit".Trim()
    built_at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    files    = @($Files)
}
$Manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $DistDir 'manifest.json') -Encoding utf8

# --- Verify native artifacts ------------------------------------------------
# A cross-built binary cannot run here; a native one is checked from a clean
# temp directory so nothing in the checkout can satisfy a repo-relative path.
if ($Target -eq $HostTriple) {
    $temp = Join-Path ([System.IO.Path]::GetTempPath()) ('haru-binaries-verify-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force -Path $temp | Out-Null
    try {
        foreach ($name in $ArtifactNames) {
            Copy-Item -LiteralPath (Join-Path $DistDir $name) -Destination (Join-Path $temp $name) -Force
        }
        Push-Location $temp
        try {
            foreach ($name in $ArtifactNames) {
                $output = & (Join-Path $temp $name) --help 2>&1
                $code = $LASTEXITCODE
                if ($code -ne 0 -or -not $output) {
                    throw "$name --help failed in a clean directory (exit $code): $output"
                }
                Write-Host "verified $name --help (clean dir)" -ForegroundColor Green
            }
        } finally {
            Pop-Location
        }
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
} else {
    Write-Host "cross build: $Target binaries cannot be executed on $HostTriple (verify in CI or on that host)" -ForegroundColor DarkGray
}

# --- Report -----------------------------------------------------------------
Write-Host ''
Write-Host "artifacts: $DistDir" -ForegroundColor Green
foreach ($file in $Files) {
    $size = '{0:N1} MB' -f ($file.bytes / 1MB)
    Write-Host ("  {0}  {1}  sha256 {2}" -f (Join-Path $DistDir $file.name), $size, $file.sha256)
}
Write-Host ("  {0}" -f (Join-Path $DistDir 'SHA256SUMS'))
Write-Host ("  {0}" -f (Join-Path $DistDir 'manifest.json'))
