# Production smoke test for the headless HARU server (`haru-server serve`).
#
# Starts the server in a temp dir against a deterministic *slow mock* model
# (scripts/fixtures/mock-model-slow.cjs) -- no real provider key or model
# call -- and verifies the production contract:
#   health/readyz, auth on data routes (incl. query-token rejection),
#   body-size limit, create + idempotent replay/conflict, running status,
#   cancel at a turn boundary, SSE replay+live with ids closing on `done`,
#   artifact fetch, and the no-checkpoint diff 404.
#
#   cargo build -p haru-server
#   pwsh scripts/smoke-headless-production.ps1
#
# Optional: -Server <path to haru-server.exe>  -KeepTemp
# Requires: node (mock model), git, curl.exe (SSE capture).

param(
    [string]$Server = '',
    [switch]$KeepTemp
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
if (-not $Server) {
    $Server = Join-Path $Root 'target\debug\haru-server.exe'
    if (-not (Test-Path $Server)) {
        $Server = Join-Path $Root 'target\release\haru-server.exe'
    }
}
if (-not (Test-Path $Server)) {
    throw "haru-server not found at $Server. Run: cargo build -p haru-server"
}
if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
    throw 'node is required for the mock model fixture'
}
if (-not (Get-Command curl.exe -ErrorAction SilentlyContinue)) {
    throw 'curl.exe is required for SSE capture'
}

function Get-FreePort {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
    return $port
}

function Get-StatusCode($Exception) {
    if ($Exception.Response -and $Exception.Response.StatusCode) {
        return [int]$Exception.Response.StatusCode
    }
    return 0
}

function Pass($Label) { Write-Output "PASS $Label" }

$Work = Join-Path $env:TEMP ("haru-prod-smoke-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
$Project = Join-Path $Work 'project'
$Data = Join-Path $Work 'data'
$OutDir = Join-Path $Work 'out'
New-Item -ItemType Directory -Force -Path $Project, $Data, $OutDir | Out-Null
Set-Content -Path (Join-Path $Project 'README.md') -Value '# HARU production smoke'
git -C $Project init -q
git -C $Project config user.email 'smoke@haru.local'
git -C $Project config user.name 'HARU Smoke'
git -C $Project add .
git -C $Project commit -qm 'initial'

$MockPort = Get-FreePort
$Port = Get-FreePort
$env:MOCK_PORT = "$MockPort"
$env:MOCK_DELAY_MS = '6000'
$Mock = Start-Process -FilePath node `
    -ArgumentList (Join-Path $PSScriptRoot 'fixtures\mock-model-slow.cjs') `
    -WindowStyle Hidden -PassThru

$bytes = New-Object byte[] 32
[System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
$Token = ($bytes | ForEach-Object { $_.ToString('x2') }) -join ''

$env:HARU_API_TOKEN = $Token
$env:HARU_BIND_ADDR = '127.0.0.1'
$env:HARU_PORT = "$Port"
$env:HARU_DATA_DIR = $Data
$env:HARU_OUT_DIR = $OutDir
$env:HARU_ALLOWED_DIRS = $Project
$env:HARU_PROVIDER_KEY = 'mock-key'
$env:MOCK_KEY = 'mock-key'
$env:HARU_MODEL_CATALOG_JSON = "[{`"id`":`"mock-slow`",`"provider`":`"mock`",`"model`":`"mock-slow`",`"endpoint`":`"http://127.0.0.1:$MockPort/v1`",`"api_key_env`":`"MOCK_KEY`",`"tier`":`"fast`",`"capabilities`":[`"chat`",`"tools`"]}]"

$ServerLog = Join-Path $Work 'haru-server.err.log'
$Haru = Start-Process -FilePath $Server -WorkingDirectory $Root -WindowStyle Hidden `
    -RedirectStandardError $ServerLog -PassThru

$Base = "http://127.0.0.1:$Port"
$Headers = @{ Authorization = "Bearer $Token" }
$SseProcess = $null

try {
    # Mock + server readiness.
    $mockReady = $false
    for ($i = 0; $i -lt 20; $i++) {
        Start-Sleep -Milliseconds 500
        try {
            Invoke-WebRequest -Uri "http://127.0.0.1:$MockPort/page" -UseBasicParsing -TimeoutSec 2 | Out-Null
            $mockReady = $true
            break
        } catch {}
    }
    if (-not $mockReady) { throw 'mock model did not start' }

    $healthy = $false
    for ($i = 0; $i -lt 30; $i++) {
        Start-Sleep -Seconds 1
        try {
            $Health = Invoke-RestMethod -Uri "$Base/health" -TimeoutSec 2
            $healthy = $true
            break
        } catch {
            if ($Haru.HasExited) {
                throw "haru-server exited early. Log: $ServerLog"
            }
        }
    }
    if (-not $healthy) { throw 'health check timed out' }
    if (-not $Health.ok) { throw 'health payload is not ok' }
    Pass 'health'

    $ready = Invoke-WebRequest -Uri "$Base/readyz" -UseBasicParsing -TimeoutSec 3
    if ($ready.StatusCode -ne 200) { throw "readyz returned $($ready.StatusCode)" }
    if (-not $ready.Headers['x-request-id']) { throw 'x-request-id header missing' }
    Pass 'readyz + x-request-id'

    # Auth: no token, and query token on an ordinary route, both rejected.
    try {
        Invoke-WebRequest -Uri "$Base/v1/tasks/task-missing" -UseBasicParsing -TimeoutSec 3 | Out-Null
        throw 'unauthenticated request unexpectedly succeeded'
    } catch {
        if ($_.Exception.Message -like '*unexpectedly*') { throw }
        if ((Get-StatusCode $_.Exception) -ne 401) { throw "expected 401 unauthenticated, got $(Get-StatusCode $_.Exception)" }
    }
    Pass 'auth required (401 without token)'

    try {
        Invoke-WebRequest -Uri "$Base/v1/tasks/task-missing?token=$Token" -UseBasicParsing -TimeoutSec 3 | Out-Null
        throw 'query-token request unexpectedly succeeded'
    } catch {
        if ($_.Exception.Message -like '*unexpectedly*') { throw }
        if ((Get-StatusCode $_.Exception) -ne 401) { throw "expected 401 query-token, got $(Get-StatusCode $_.Exception)" }
    }
    Pass 'query token rejected on ordinary routes (401)'

    try {
        Invoke-WebRequest -Uri "$Base/v1/tasks/task-missing" -Headers $Headers -UseBasicParsing -TimeoutSec 3 | Out-Null
        throw 'missing task unexpectedly succeeded'
    } catch {
        if ($_.Exception.Message -like '*unexpectedly*') { throw }
        if ((Get-StatusCode $_.Exception) -ne 404) { throw "expected 404 missing task, got $(Get-StatusCode $_.Exception)" }
    }
    Pass 'authenticated 404 for unknown task'

    # Body limit: a >1 MiB JSON body is rejected before the handler runs.
    $bigGoal = 'x' * (1200 * 1024)
    $bigBody = @{ kind = 'pr'; goal = $bigGoal; dir = $Project } | ConvertTo-Json -Depth 5
    try {
        Invoke-WebRequest -Method Post -Uri "$Base/v1/tasks" -Headers $Headers `
            -ContentType 'application/json' -Body $bigBody -UseBasicParsing -TimeoutSec 10 | Out-Null
        throw 'oversized body unexpectedly accepted'
    } catch {
        if ($_.Exception.Message -like '*unexpectedly*') { throw }
        if ((Get-StatusCode $_.Exception) -ne 413) { throw "expected 413 oversized body, got $(Get-StatusCode $_.Exception)" }
    }
    Pass 'body limit (413)'

    # Create + idempotency (header-less body key).
    $createBody = @{
        kind = 'pr'
        goal = 'Review the smoke project'
        dir = $Project
        idempotency_key = 'prod-smoke-cancel-1'
        timeout_ms = 120000
        model = 'mock-slow'
    } | ConvertTo-Json -Depth 5
    $Created = Invoke-RestMethod -Method Post -Uri "$Base/v1/tasks" -Headers $Headers `
        -ContentType 'application/json' -Body $createBody -TimeoutSec 10
    if (-not $Created.id) { throw 'create returned no id' }
    $TaskId = $Created.id
    Pass "create (202) id=$TaskId"

    $ReplayResponse = Invoke-WebRequest -Method Post -Uri "$Base/v1/tasks" -Headers $Headers `
        -ContentType 'application/json' -Body $createBody -UseBasicParsing -TimeoutSec 10
    if ($ReplayResponse.StatusCode -ne 200) { throw "idempotent replay expected 200, got $($ReplayResponse.StatusCode)" }
    $Replay = $ReplayResponse.Content | ConvertFrom-Json
    if ($Replay.id -ne $TaskId) { throw 'idempotent replay returned a different task' }
    Pass 'idempotent replay (200, same id)'

    $conflictBody = @{
        kind = 'pr'; goal = 'A different goal'; dir = $Project
        idempotency_key = 'prod-smoke-cancel-1'; model = 'mock-slow'
    } | ConvertTo-Json -Depth 5
    try {
        Invoke-WebRequest -Method Post -Uri "$Base/v1/tasks" -Headers $Headers `
            -ContentType 'application/json' -Body $conflictBody -UseBasicParsing -TimeoutSec 10 | Out-Null
        throw 'idempotency conflict unexpectedly succeeded'
    } catch {
        if ($_.Exception.Message -like '*unexpectedly*') { throw }
        if ((Get-StatusCode $_.Exception) -ne 409) { throw "expected 409 idempotency conflict, got $(Get-StatusCode $_.Exception)" }
    }
    Pass 'idempotency conflict (409)'

    # SSE: subscribe (query token is allowed here only), observe running,
    # cancel at the turn boundary, stream must close on `done`.
    $SseFile = Join-Path $Work 'events.sse'
    $SseProcess = Start-Process -FilePath 'curl.exe' `
        -ArgumentList @('-sS', '-N', '--max-time', '30', "$Base/v1/tasks/$TaskId/events?token=$Token", '-o', $SseFile) `
        -WindowStyle Hidden -PassThru

    $View = $null
    for ($i = 0; $i -lt 30; $i++) {
        $View = Invoke-RestMethod -Uri "$Base/v1/tasks/$TaskId" -Headers $Headers -TimeoutSec 3
        if ($View.status -eq 'running') { break }
        if ($View.status -in @('completed', 'failed', 'cancelled')) { break }
        Start-Sleep -Milliseconds 500
    }
    if ($View.status -ne 'running') { throw "task never reached running (status=$($View.status))" }
    Pass 'task running'

    $Cancel = Invoke-RestMethod -Method Post -Uri "$Base/v1/tasks/$TaskId/cancel" -Headers $Headers -TimeoutSec 10
    if (-not $Cancel.cancelled) { throw 'cancel was not accepted' }
    Pass 'cancel accepted (202)'

    for ($i = 0; $i -lt 40; $i++) {
        $View = Invoke-RestMethod -Uri "$Base/v1/tasks/$TaskId" -Headers $Headers -TimeoutSec 3
        if ($View.status -in @('cancelled', 'completed', 'failed')) { break }
        Start-Sleep -Milliseconds 500
    }
    if ($View.status -ne 'cancelled') { throw "task did not cancel (status=$($View.status) error=$($View.error))" }
    Pass 'task cancelled at turn boundary'

    for ($i = 0; $i -lt 40; $i++) {
        if ($SseProcess.HasExited) { break }
        Start-Sleep -Milliseconds 500
    }
    if (-not $SseProcess.HasExited) {
        Stop-Process -Id $SseProcess.Id -Force -ErrorAction SilentlyContinue
        throw 'SSE stream did not close after the terminal event'
    }
    $SseText = Get-Content $SseFile -Raw
    if ($SseText -notmatch 'event: done') { throw "SSE missing terminal done event: $SseText" }
    if ($SseText -notmatch 'id: \d+') { throw "SSE missing id: fields: $SseText" }
    if ($SseText -notmatch 'queued') { throw "SSE missing replayed queued event: $SseText" }
    Pass 'SSE replay + live + terminal close'

    # Artifact exists for the cancelled task; a read-only task has no diff.
    $Artifact = Invoke-WebRequest -Uri "$Base/v1/tasks/$TaskId/artifact" -Headers $Headers -UseBasicParsing -TimeoutSec 10
    if ($Artifact.StatusCode -ne 200) { throw "artifact expected 200, got $($Artifact.StatusCode)" }
    if ($Artifact.Content -notmatch 'Review the smoke project') { throw 'artifact does not contain the goal' }
    Pass 'artifact (200)'

    try {
        Invoke-WebRequest -Uri "$Base/v1/tasks/$TaskId/diff" -Headers $Headers -UseBasicParsing -TimeoutSec 10 | Out-Null
        throw 'diff unexpectedly succeeded for a read-only task'
    } catch {
        if ($_.Exception.Message -like '*unexpectedly*') { throw }
        if ((Get-StatusCode $_.Exception) -ne 404) { throw "expected 404 no-checkpoint diff, got $(Get-StatusCode $_.Exception)" }
    }
    Pass 'diff without checkpoint (404)'

    # Durability spot-check: the task snapshot landed on disk.
    if (-not (Test-Path (Join-Path $Data 'tasks.json'))) {
        throw 'tasks.json snapshot was not persisted under HARU_DATA_DIR'
    }
    Pass 'durable task snapshot on disk'

    Write-Output 'PRODUCTION SMOKE OK'
} finally {
    if ($SseProcess -and -not $SseProcess.HasExited) {
        Stop-Process -Id $SseProcess.Id -Force -ErrorAction SilentlyContinue
    }
    if ($Haru -and -not $Haru.HasExited) { Stop-Process -Id $Haru.Id -Force -ErrorAction SilentlyContinue }
    if ($Mock -and -not $Mock.HasExited) { Stop-Process -Id $Mock.Id -Force -ErrorAction SilentlyContinue }
    if ($KeepTemp) {
        Write-Output "Temp kept: $Work (server log: $ServerLog)"
    } else {
        Remove-Item $Work -Recurse -Force -ErrorAction SilentlyContinue
    }
}
