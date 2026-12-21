# Runs the HARU CLI from a checkout. Forward everything.
#
#   pwsh scripts/haru.ps1
#   pwsh scripts/haru.ps1 "add a health endpoint"
#   pwsh scripts/haru.ps1 connect
#   pwsh scripts/haru.ps1 doctor --json

param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$HaruArgs
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$release = Join-Path $root 'target\release\haru-cli.exe'
$debug = Join-Path $root 'target\debug\haru-cli.exe'

if (Test-Path -LiteralPath $release) {
    $exe = $release
} elseif (Test-Path -LiteralPath $debug) {
    $exe = $debug
} else {
    Push-Location $root
    try {
        cargo build -p haru-cli --bin haru-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
    $exe = $debug
}

& $exe @HaruArgs
exit $LASTEXITCODE
