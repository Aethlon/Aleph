# Sync the VANTA engine crates from the source checkout into HARU.
#
# The release build must stay self-contained: HARU never links against a
# directory outside the repository. This script is the developer bridge between
# the source checkout and crates/vanta-*.
#
#   pwsh scripts/sync-vanta.ps1                 # one sync
#   pwsh scripts/sync-vanta.ps1 -Watch          # sync on source changes
#   pwsh scripts/sync-vanta.ps1 -Check          # fail if the vendored tree drifts
#
# A first run is an upgrade, not a copy: the source must already be the version
# HARU targets. Review the diff and run cargo check after the sync.

[CmdletBinding()]
param(
  [string]$Source = "C:\Users\jenit\Desktop\BuildPublic\vanta",
  [switch]$Watch,
  [switch]$Check,
  [switch]$NoCargoCheck
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$vendoredRoot = Join-Path $repo "crates"
$manifestPath = Join-Path $vendoredRoot "vanta-sync.json"
$crates = @(
  "vanta-core",
  "vanta-incremental",
  "vanta-parser",
  "vanta-index",
  "vanta-query",
  "vanta-world"
)

function Get-RepoHead([string]$path) {
  try {
    return (git -C $path rev-parse HEAD 2>$null).Trim()
  } catch {
    return ""
  }
}

function Get-FileMap([string]$root) {
  $map = @{}
  if (-not (Test-Path $root)) { return $map }
  Get-ChildItem -Path $root -Recurse -File | ForEach-Object {
    if ($_.FullName -match "\\target\\") { return }
    $relative = $_.FullName.Substring($root.Length).TrimStart('\', '/')
    $map[$relative] = (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash
  }
  return $map
}

function Assert-VendoredMatchesManifest() {
  if (-not (Test-Path $manifestPath)) {
    throw "No vanta-sync.json; run scripts/sync-vanta.ps1 first."
  }
  $manifest = Get-Content -Raw $manifestPath | ConvertFrom-Json
  $problems = @()
  foreach ($crate in $crates) {
    $cratePath = Join-Path $vendoredRoot $crate
    $current = Get-FileMap $cratePath
    $recorded = $manifest.crates.$crate
    if (-not $recorded) { $problems += "$crate is missing from the manifest"; continue }
    foreach ($file in $recorded.PSObject.Properties.Name) {
      if (-not $current.ContainsKey($file)) {
        $problems += "$crate/$file is missing"
      } elseif ($current[$file] -ne $recorded.$file) {
        $problems += "$crate/$file has local changes"
      }
    }
    foreach ($file in $current.Keys) {
      if (-not $recorded.PSObject.Properties.Name.Contains($file)) {
        $problems += "$crate/$file is not in the manifest"
      }
    }
  }
  if ($problems.Count -gt 0) {
    $problems | ForEach-Object { Write-Host "  drift: $_" -ForegroundColor Yellow }
    throw "Vendored VANTA does not match vanta-sync.json."
  }
}

function Sync-Once {
  if (-not (Test-Path $Source)) {
    throw "VANTA source not found: $Source"
  }
  $head = Get-RepoHead $Source
  $record = [ordered]@{
    source = (Resolve-Path $Source).Path
    source_head = $head
    synced_at = (Get-Date).ToString("o")
    crates = @{}
  }

  foreach ($crate in $crates) {
    $from = Join-Path $Source "crates\$crate"
    $to = Join-Path $vendoredRoot $crate
    if (-not (Test-Path $from)) {
      throw "Source crate missing: $from"
    }
    New-Item -ItemType Directory -Force -Path $to | Out-Null

    # Copy only the files the vendored crates own. `target/` and local notes
    # never come across; HARU-specific tests stay where they are.
    $copied = @{}
    Get-ChildItem -Path $from -Recurse -File | ForEach-Object {
      if ($_.FullName -match "\\target\\") { return }
      $relative = $_.FullName.Substring($from.Length).TrimStart('\', '/')
      if ($relative -match '^(Cargo\.toml|README|LICENSE|src[\\/])') {
        $destination = Join-Path $to $relative
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
        Copy-Item -LiteralPath $_.FullName -Destination $destination -Force
        $copied[$relative] = (Get-FileHash -Algorithm SHA256 -LiteralPath $destination).Hash
      }
    }
    $record.crates[$crate] = $copied
    Write-Host ("  synced {0} ({1} files)" -f $crate, $copied.Count) -ForegroundColor DarkGray
  }

  $record | ConvertTo-Json -Depth 8 | Set-Content -Encoding UTF8 $manifestPath
  Write-Host "VANTA sync complete: $head" -ForegroundColor Green

  if (-not $NoCargoCheck) {
    Push-Location $repo
    try {
      & cargo check -p vanta-core -p vanta-incremental -p vanta-parser -p vanta-index -p vanta-query -p vanta-world
      if ($LASTEXITCODE -ne 0) { throw "cargo check failed after VANTA sync" }
    } finally {
      Pop-Location
    }
  }
}

if ($Check) {
  Assert-VendoredMatchesManifest
  Write-Host "Vendored VANTA matches vanta-sync.json." -ForegroundColor Green
  exit 0
}

Sync-Once

if ($Watch) {
  Write-Host "Watching $Source for changes (Ctrl+C to stop)…" -ForegroundColor Cyan
  $watchers = @()
  foreach ($crate in $crates) {
    $path = Join-Path $Source "crates\$crate\src"
    if (-not (Test-Path $path)) { continue }
    $watcher = New-Object System.IO.FileSystemWatcher
    $watcher.Path = $path
    $watcher.IncludeSubdirectories = $true
    $watcher.Filter = "*.rs"
    $watcher.NotifyFilter = [System.IO.NotifyFilters]::LastWrite -bor [System.IO.NotifyFilters]::FileName
    $watcher.EnableRaisingEvents = $true
    $watchers += $watcher
  }
  $last = Get-Date
  while ($true) {
    Start-Sleep -Milliseconds 400
    $changed = $false
    foreach ($watcher in $watchers) {
      $raised = $false
      while ($null -ne $watcher.WaitForChanged([System.IO.WatcherChangeTypes]::All, 1)) { $raised = $true }
      if ($raised) { $changed = $true }
    }
    if ($changed -and ((Get-Date) - $last).TotalMilliseconds -gt 500) {
      $last = Get-Date
      try { Sync-Once } catch { Write-Host "sync failed: $_" -ForegroundColor Red }
    }
  }
}
