# End-to-end check for the terminal CLI without a model or the desktop.
#
#   pwsh scripts/verify-cli.ps1
#   pwsh scripts/verify-cli.ps1 -Rebuild
#
# Starts two fake backends (the desktop daemon API and the headless server API),
# points HARU_HOME at a temp profile, and asserts the rendered output. This is
# the fast regression gate for the client, renderer and config; the real
# harness is exercised separately.

param(
    [switch]$Rebuild
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cli = Join-Path $root 'target\debug\haru-cli.exe'
$fakeDaemon = Join-Path $PSScriptRoot 'fixtures\fake-daemon.mjs'
$fakeServer = Join-Path $PSScriptRoot 'fixtures\fake-server.mjs'
$home2 = Join-Path $env:TEMP ("haru-cli-verify-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
$db = Join-Path $home2 'telemetry.sqlite'
$script:failures = 0

function Check([string]$name, [bool]$ok, [string]$detail = '') {
    if ($ok) {
        Write-Host "  PASS  $name" -ForegroundColor Green
    } else {
        Write-Host "  FAIL  $name" -ForegroundColor Red
        if ($detail) { Write-Host "        $detail" -ForegroundColor DarkGray }
        $script:failures++
    }
}

function Test-Port([int]$port) {
    try {
        $client = [System.Net.Sockets.TcpClient]::new()
        $client.Connect('127.0.0.1', $port)
        $client.Close()
        return $true
    } catch {
        return $false
    }
}

function Wait-Port([int]$port) {
    for ($i = 0; $i -lt 40; $i++) {
        if (Test-Port $port) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return $false
}

if ($Rebuild -or -not (Test-Path -LiteralPath $cli)) {
    Push-Location $root
    try {
        cargo build -p haru-cli --bin haru-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

New-Item -ItemType Directory -Force -Path $home2 | Out-Null
@'
version = 1

[provider]
id = "fake"
model = "fake-model"
endpoint = "http://127.0.0.1:9/v1"
api_key = "fake-key"

[daemon]
auto_start = true
'@ | Set-Content -LiteralPath (Join-Path $home2 'cli.toml') -Encoding utf8

$daemonJson = @'
{
  "base_url": "http://127.0.0.1:4399",
  "token": "haru_remote_test",
  "version": "0.1.0",
  "pid": 1,
  "started_ms": 1
}
'@
# No BOM: the real app writes this file from Rust, and a BOM is a failure case
# the loader tolerates but the fixture should not depend on.
[IO.File]::WriteAllText((Join-Path $home2 'daemon.json'), $daemonJson, [Text.UTF8Encoding]::new($false))

$env:HARU_HOME = $home2
$env:HARU_TELEMETRY_DB = $db
$env:NO_COLOR = '1'

$daemonProcess = Start-Process node -ArgumentList $fakeDaemon -PassThru -WindowStyle Hidden
$serverProcess = Start-Process node -ArgumentList $fakeServer -PassThru -WindowStyle Hidden

try {
    if (-not (Wait-Port 4399)) { throw 'fake daemon did not start on 4399' }
    if (-not (Wait-Port 4398)) { throw 'fake server did not start on 4398' }

    Write-Host "`nCLI verification" -ForegroundColor Cyan
    Write-Host "  home $home2"
    Write-Host "  cli  $cli`n"

    $out = & $cli "say hello" --local 2>&1 | Out-String
    Check 'desktop stream' ($out -match 'Hello from the fake daemon') $out
    Check 'header shows model' ($out -match 'fake / fake-model') $out
    Check 'tool trace' ($out -match 'read_file') $out
    Check 'verification line' ($out -match 'verification green') $out
    Check 'footer tokens' ($out -match '1,234 tokens') $out

    $out = & $cli --remote --server http://127.0.0.1:4398 --token server-token --dir $root "review the change" 2>&1 | Out-String
    Check 'remote stream' ($out -match 'remote agent finished') $out
    Check 'remote tool trace' ($out -match 'read_file') $out

    $doctor = & $cli doctor --json 2>&1 | Out-String | ConvertFrom-Json
    Check 'doctor finds the daemon' ($doctor.desktop.healthy -eq $true)
    Check 'doctor reports config' ($doctor.config.connected -eq $true)
    Check 'doctor reports telemetry' ($doctor.telemetry.schema_version -eq 1)

    $out = & $cli telemetry summary --days 7 2>&1 | Out-String
    Check 'telemetry summary runs' ($LASTEXITCODE -eq 0) $out

    $out = & $cli update --check 2>&1 | Out-String
    Check 'update reports no channel' ($out -match 'no update channel') $out

    if ($script:failures -eq 0) {
        Remove-Item -Recurse -Force $home2 -ErrorAction SilentlyContinue
    }
} finally {
    Stop-Process -Id $daemonProcess.Id -Force -ErrorAction SilentlyContinue
    Stop-Process -Id $serverProcess.Id -Force -ErrorAction SilentlyContinue
}

if ($script:failures -gt 0) {
    Write-Host "`n$($script:failures) check(s) failed. Profile kept: $home2" -ForegroundColor Red
    exit 1
}
Write-Host "`nAll CLI checks passed." -ForegroundColor Green
exit 0
