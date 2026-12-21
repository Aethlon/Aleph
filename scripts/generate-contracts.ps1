# Generates the TypeScript contracts from haru-protocol.
# Pass -Check to verify without writing.
param([switch]$Check)

$ErrorActionPreference = "Stop"
$arguments = @()
if ($Check) { $arguments += "--check" }
node (Join-Path $PSScriptRoot "generate-contracts.mjs") @arguments
exit $LASTEXITCODE
