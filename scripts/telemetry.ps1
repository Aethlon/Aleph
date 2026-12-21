# Builds (once) and runs the telemetry CLI against the installed app database.
#
#   pwsh scripts/telemetry.ps1 summary --days 7
#   pwsh scripts/telemetry.ps1 runs --limit 20
#   pwsh scripts/telemetry.ps1 export --out telemetry-out
#
# A release binary wins over a debug one; if neither exists the debug build is
# produced first. Everything after the script name is forwarded verbatim.

param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$TelemetryArgs
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$releaseExe = Join-Path $root 'target\release\haru-telemetry.exe'
$debugExe = Join-Path $root 'target\debug\haru-telemetry.exe'

if (Test-Path -LiteralPath $releaseExe) {
    $exe = $releaseExe
} elseif (Test-Path -LiteralPath $debugExe) {
    $exe = $debugExe
} else {
    Push-Location $root
    try {
        cargo build -p haru-telemetry --bin haru-telemetry
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
    $exe = $debugExe
}

& $exe @TelemetryArgs
exit $LASTEXITCODE
