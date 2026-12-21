# Installs the HARU terminal CLI for the current user.
#
#   pwsh scripts/install-cli.ps1
#   pwsh scripts/install-cli.ps1 -Release
#
# Copies haru-cli.exe (and haru-telemetry.exe when present) to
# %LOCALAPPDATA%\HARU\bin, writes a `haru.cmd` shim, and adds that directory to
# the user PATH. Open a new terminal afterwards and type `haru`.

param(
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$workspace = $root
$profileName = if ($Release) { 'release' } else { 'debug' }
$binDir = Join-Path $env:LOCALAPPDATA 'HARU\bin'

$cli = Join-Path $workspace "target\$profileName\haru-cli.exe"
if (-not (Test-Path -LiteralPath $cli)) {
    # Fall back to the other profile before building.
    $other = if ($Release) { 'debug' } else { 'release' }
    $candidate = Join-Path $workspace "target\$other\haru-cli.exe"
    if (Test-Path -LiteralPath $candidate) {
        $cli = $candidate
        $profileName = $other
    }
}
if (-not (Test-Path -LiteralPath $cli)) {
    Write-Host "building haru-cli ($profileName)..." -ForegroundColor Cyan
    Push-Location $workspace
    try {
        $args = @('build', '-p', 'haru-cli', '--bin', 'haru-cli')
        if ($Release) { $args = @('build', '--release', '-p', 'haru-cli', '--bin', 'haru-cli') }
        & cargo @args
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
    $cli = Join-Path $workspace "target\$profileName\haru-cli.exe"
}

New-Item -ItemType Directory -Force -Path $binDir | Out-Null
Copy-Item -LiteralPath $cli -Destination (Join-Path $binDir 'haru-cli.exe') -Force

$telemetry = Join-Path $workspace "target\$profileName\haru-telemetry.exe"
if (Test-Path -LiteralPath $telemetry) {
    Copy-Item -LiteralPath $telemetry -Destination (Join-Path $binDir 'haru-telemetry.exe') -Force
}

$shim = "@echo off`r`n`"%~dp0haru-cli.exe`" %*`r`n"
Set-Content -LiteralPath (Join-Path $binDir 'haru.cmd') -Value $shim -Encoding ascii

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$parts = @()
if ($userPath) { $parts = $userPath -split ';' | Where-Object { $_ -and $_.Trim() } }
if ($parts -notcontains $binDir) {
    $next = (@($parts) + $binDir) -join ';'
    [Environment]::SetEnvironmentVariable('Path', $next, 'User')
    Write-Host "added to user PATH: $binDir"
}

Write-Host ""
Write-Host "installed $binDir\haru-cli.exe" -ForegroundColor Green
Write-Host "shim      $binDir\haru.cmd" -ForegroundColor Green
Write-Host ""
Write-Host "open a new terminal, then:"
Write-Host "  haru              interactive agent window"
Write-Host "  haru connect      connect a model"
Write-Host "  haru doctor       diagnostics"
Write-Host ""
Write-Host "The first run starts the desktop if it is not already running." -ForegroundColor DarkGray
