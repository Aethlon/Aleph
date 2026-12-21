# Verify a HARU release directory without building or installing anything.
#
# Checks the failure modes that have actually bitten this pipeline:
#   * a stale dist-release copy that no longer matches the bundled installer
#   * a latest.json signature that does not match the updater .sig
#   * a BOM or non-UTF-8 manifest (the updater parses it with serde_json)
#   * a missing MSI, updater payload, or CHECKSUMS entry
#
# Usage:
#   pwsh scripts/verify-release.ps1
#   pwsh scripts/verify-release.ps1 -DistDir dist-release -BundleDir target/release/bundle

[CmdletBinding()]
param(
    [string]$DistDir = 'dist-release',
    [string]$BundleDir = 'target/release/bundle'
)

$ErrorActionPreference = 'Stop'
$script:Failures = 0

function Check {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][bool]$Ok,
        [string]$Detail = ''
    )
    $suffix = if ($Detail) { " ($Detail)" } else { '' }
    if ($Ok) {
        Write-Host ("  OK   {0}{1}" -f $Name, $suffix) -ForegroundColor Green
    } else {
        Write-Host ("  FAIL {0}{1}" -f $Name, $suffix) -ForegroundColor Red
        $script:Failures++
    }
}

function Get-Sha256 {
    param([Parameter(Mandatory = $true)][string]$Path)
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

$dist = (Resolve-Path -LiteralPath $DistDir).Path
$bundle = (Resolve-Path -LiteralPath $BundleDir).Path

$installer = Get-ChildItem -LiteralPath $dist -Filter '*-setup.exe' -File | Select-Object -First 1
Check 'installer present in dist-release' ($null -ne $installer)
if (-not $installer) { exit 1 }

$installerHash = Get-Sha256 $installer.FullName
$checksumsPath = Join-Path $dist 'CHECKSUMS.txt'
$checksums = if (Test-Path -LiteralPath $checksumsPath) { Get-Content -LiteralPath $checksumsPath -Raw } else { '' }
Check 'CHECKSUMS.txt contains the installer hash' ($checksums.Contains($installerHash)) $installerHash

$nsisDir = Join-Path $bundle 'nsis'
$nsis = if (Test-Path -LiteralPath $nsisDir) {
    Get-ChildItem -LiteralPath $nsisDir -Filter '*-setup.exe' -File | Select-Object -First 1
} else { $null }
Check 'NSIS bundle present' ($null -ne $nsis)
if ($nsis) {
    Check 'dist-release installer matches the NSIS bundle' ((Get-Sha256 $nsis.FullName) -eq $installerHash)
}

$updaterDir = Join-Path $dist 'updater'
$updater = if (Test-Path -LiteralPath $updaterDir) {
    Get-ChildItem -LiteralPath $updaterDir -Filter '*-setup.exe' -File | Select-Object -First 1
} else { $null }
Check 'updater payload present' ($null -ne $updater)
if ($updater) {
    Check 'updater payload matches the installer' ((Get-Sha256 $updater.FullName) -eq $installerHash)
}

$manifestPath = Join-Path $dist 'latest.json'
$manifestBytes = [System.IO.File]::ReadAllBytes($manifestPath)
$hasBom = $manifestBytes.Length -ge 3 -and
    $manifestBytes[0] -eq 0xEF -and $manifestBytes[1] -eq 0xBB -and $manifestBytes[2] -eq 0xBF
Check 'latest.json has no UTF-8 BOM' (-not $hasBom)

$manifestJson = [System.Text.Encoding]::UTF8.GetString($manifestBytes)
$manifest = $manifestJson | ConvertFrom-Json
Check 'latest.json parses' ($null -ne $manifest.version) $manifest.version
Check 'manifest version appears in the installer name' ($installer.Name.Contains($manifest.version))

$platform = $manifest.platforms.'windows-x86_64'
Check 'manifest has a windows-x86_64 entry' ($null -ne $platform)
if ($platform) {
    Check 'manifest URL names the installer' ($platform.url.EndsWith($installer.Name)) $platform.url
    if ($updater) {
        $sigPath = Join-Path $updater.DirectoryName ($updater.Name + '.sig')
        Check 'updater .sig present' (Test-Path -LiteralPath $sigPath)
        if (Test-Path -LiteralPath $sigPath) {
            $sig = [System.IO.File]::ReadAllText($sigPath, [System.Text.Encoding]::ASCII).Trim()
            Check 'manifest signature matches the updater .sig' ($sig -eq $platform.signature)
        }
    }
}

$msiDir = Join-Path $bundle 'msi'
$msi = if (Test-Path -LiteralPath $msiDir) {
    Get-ChildItem -LiteralPath $msiDir -Filter '*.msi' -File | Select-Object -First 1
} else { $null }
Check 'MSI present' ($null -ne $msi)
if ($msi) {
    Check 'MSI signature present' (Test-Path -LiteralPath ("{0}.sig" -f $msi.FullName))
}

if ($script:Failures -gt 0) {
    Write-Host ("`n{0} check(s) failed" -f $script:Failures) -ForegroundColor Red
    exit 1
}
Write-Host "`nAll release checks passed" -ForegroundColor Green
