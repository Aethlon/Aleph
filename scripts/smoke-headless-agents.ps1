# Headless multi-agent + trigger smoke test for `haru-server`.
#
# Starts the server in a fresh temp data dir against a deterministic mock
# model (scripts/fixtures/mock-model-agents.cjs -- model name selects the
# reply delay, so "agent alpha" answers in ~2.5s and "agent beta" in ~9s;
# no real provider key or model call) with a random API token, then checks:
#
#   1. health/models on a fresh temp data dir;
#   2. agents: create two agents (different models/prompts), send a prompt
#      to each, assert tasks appear and their SSE streams stay isolated
#      (each stream carries only its own model, ends completed/cancelled
#      respectively), cancel beta, and verify alpha still completes a
#      follow-up prompt afterwards;
#   3. webhook trigger: valid HMAC-SHA256 signature creates a task;
#      a bad signature is rejected (401/403) and an exact replay of the
#      valid request is rejected (401/409), neither creating a task;
#   4. schedule trigger: exactly one task fires per interval (no storm),
#      then none after the trigger is disabled;
#   5. restart on the same data dir: agents/triggers/tasks persist and an
#      overdue schedule fires exactly once (no catch-up storm there either).
#
# The agents/triggers HTTP routes may still be landing. This script probes
# the expected route shapes; when a route is absent (404/405) the affected
# section prints `SKIP ... <route>` and the rest still runs -- section 2
# then falls back to exercising the same isolation/cancel behaviour through
# the existing POST /v1/tasks route with per-model routing. A route that
# exists but misbehaves is a real failure, not a skip.
#
#   pwsh scripts/smoke-headless-agents.ps1            # reuse existing binary
#   pwsh scripts/smoke-headless-agents.ps1 -Build     # cargo build first
#
# Optional: -Server <path to haru-server.exe>  -KeepTemp
#           -AlphaDelayMs <n>  -BetaDelayMs <n>  (beta must exceed alpha)
# Requires: node (mock model), git, curl.exe (SSE capture).
#
# The user's real data dir and any running desktop app are never touched:
# data, project and ports are all chosen fresh under $env:TEMP.

param(
    [string]$Server = '',
    [switch]$Build,
    [switch]$KeepTemp,
    [int]$AlphaDelayMs = 2500,
    [int]$BetaDelayMs = 9000
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
if ($Build) {
    cargo build -p haru-server
    if ($LASTEXITCODE -ne 0) { throw "cargo build -p haru-server failed ($LASTEXITCODE)" }
}
if (-not $Server) {
    $Server = Join-Path $Root 'target\debug\haru-server.exe'
    if (-not (Test-Path $Server)) {
        $Server = Join-Path $Root 'target\release\haru-server.exe'
    }
}
if (-not (Test-Path $Server)) {
    throw "haru-server not found at $Server. Run: cargo build -p haru-server (or pass -Server)"
}
if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
    throw 'node is required for the mock model fixture'
}
if (-not (Get-Command curl.exe -ErrorAction SilentlyContinue)) {
    throw 'curl.exe is required for SSE capture'
}
if ($BetaDelayMs -le $AlphaDelayMs + 2000) {
    throw "-BetaDelayMs ($BetaDelayMs) must exceed -AlphaDelayMs ($AlphaDelayMs) by >2000ms so beta is still running when alpha finishes"
}

# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------

function Get-FreePort {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
    return $port
}

function New-RandomHex([int]$ByteCount = 32) {
    $rawBytes = New-Object byte[] $ByteCount
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($rawBytes)
    return (($rawBytes | ForEach-Object { $_.ToString('x2') }) -join '')
}

function Pass($Label) { Write-Output "PASS $Label" }

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

$script:Sections = [ordered]@{
    health = 'SKIP'
    agents = 'SKIP'
    isolation = 'SKIP'
    webhook = 'SKIP'
    schedule = 'SKIP'
    restart = 'SKIP'
}

function Set-Section([string]$Name, [string]$Status, [string]$Note = '') {
    $script:Sections[$Name] = $Status
    if ($Note) {
        Write-Output "$Status section=$Name $Note"
    } else {
        Write-Output "$Status section=$Name"
    }
}

function Skip-Section([string]$Name, [string]$Reason) {
    Set-Section $Name 'SKIP' $Reason
}

# Raw HTTP that returns status + body instead of throwing on HTTP errors, so
# route probing can distinguish 404/405 (route not landed yet -> SKIP) from
# a route that exists and misbehaves (real failure).
function Invoke-Raw([string]$Method, [string]$Uri, $Headers = $null, $Body = $null, [int]$TimeoutSec = 15) {
    $params = @{
        Method = $Method
        Uri = $Uri
        TimeoutSec = $TimeoutSec
        UseBasicParsing = $true
    }
    if ($Headers) { $params.Headers = $Headers }
    if ($null -ne $Body) {
        $params.Body = $Body
        $params.ContentType = 'application/json'
    }
    # -SkipHttpErrorCheck is pwsh 7+; on Windows PowerShell the same status
    # and body are recovered from the WebException response instead.
    $supportsSkipHttpErrorCheck = (Get-Command Invoke-WebRequest).Parameters.ContainsKey('SkipHttpErrorCheck')
    if ($supportsSkipHttpErrorCheck) { $params.SkipHttpErrorCheck = $true }
    try {
        $resp = Invoke-WebRequest @params
        $content = ''
        if ($null -ne $resp.Content) { $content = [string]$resp.Content }
        $json = $null
        if ($content.Trim()) {
            try { $json = $content | ConvertFrom-Json } catch { $json = $null }
        }
        return [pscustomobject]@{ Status = [int]$resp.StatusCode; Content = $content; Json = $json }
    } catch {
        $status = 0
        $content = $_.Exception.Message
        try {
            $httpResp = $_.Exception.Response
            if ($null -ne $httpResp) {
                $status = [int]$httpResp.StatusCode
                if ($httpResp.Content -is [string]) {
                    $content = $httpResp.Content
                } else {
                    $stream = $httpResp.GetResponseStream()
                    if ($null -ne $stream) {
                        $reader = New-Object System.IO.StreamReader($stream)
                        $content = $reader.ReadToEnd()
                        $reader.Dispose()
                    }
                }
            }
        } catch {}
        $json = $null
        if ($content.Trim()) {
            try { $json = $content | ConvertFrom-Json } catch { $json = $null }
        }
        return [pscustomobject]@{ Status = $status; Content = $content; Json = $json }
    }
}

function Test-OkStatus([int]$Status) { return ($Status -ge 200 -and $Status -lt 300) }
function Test-MissingStatus([int]$Status) { return ($Status -eq 404 -or $Status -eq 405) }

function Get-Prop($Obj, [string]$Name) {
    if ($null -eq $Obj) { return $null }
    if ($Obj -is [System.Collections.IEnumerable] -and $Obj -isnot [string]) { return $null }
    $prop = $Obj.PSObject.Properties[$Name]
    if ($null -eq $prop) { return $null }
    return $prop.Value
}

# Shallow field lookup, then one level of nesting under common wrapper keys.
# Agent/trigger route shapes are still landing, so ids may live at the top
# level or under agent/task/run/trigger/data.
function Find-Field($Obj, [string[]]$Names) {
    foreach ($name in $Names) {
        $value = Get-Prop $Obj $name
        if ($null -ne $value -and [string]$value -ne '') { return [string]$value }
    }
    foreach ($wrapper in @('agent', 'task', 'run', 'trigger', 'data', 'item', 'result')) {
        $inner = Get-Prop $Obj $wrapper
        if ($null -ne $inner) {
            foreach ($name in $Names) {
                $value = Get-Prop $inner $name
                if ($null -ne $value -and [string]$value -ne '') { return [string]$value }
            }
        }
    }
    return $null
}

function Find-NestedId($Obj, [string[]]$Wrappers) {
    foreach ($wrapper in $Wrappers) {
        $inner = Get-Prop $Obj $wrapper
        if ($null -ne $inner) {
            $id = Get-Prop $inner 'id'
            if ($null -ne $id -and [string]$id -ne '') { return [string]$id }
        }
    }
    return $null
}

# Normalise status spellings across route generations.
function Convert-Status($View) {
    $raw = Get-Prop $View 'status'
    if ($null -eq $raw) { $raw = Get-Prop $View 'state' }
    if ($null -eq $raw) { return '' }
    $s = ([string]$raw).Trim().ToLowerInvariant()
    if ($s -in @('succeeded', 'success', 'done', 'finished')) { return 'completed' }
    if ($s -eq 'canceled') { return 'cancelled' }
    return $s
}

function Test-TerminalStatus([string]$Status) {
    return ($Status -in @('completed', 'failed', 'cancelled', 'timed_out', 'error'))
}

function Get-HmacSha256Hex([string]$Secret, [string]$BodyRaw) {
    $hmac = [System.Security.Cryptography.HMACSHA256]::new([System.Text.Encoding]::UTF8.GetBytes($Secret))
    try {
        $hash = $hmac.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($BodyRaw))
        return (($hash | ForEach-Object { $_.ToString('x2') }) -join '')
    } finally {
        $hmac.Dispose()
    }
}

# ---------------------------------------------------------------------------
# Setup: fresh temp project/data/out, mock model, random tokens
# ---------------------------------------------------------------------------

$Work = Join-Path $env:TEMP ("haru-agents-smoke-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
$Project = Join-Path $Work 'project'
$Data = Join-Path $Work 'data'
$OutDir = Join-Path $Work 'out'
New-Item -ItemType Directory -Force -Path $Project, $Data, $OutDir | Out-Null

# The try/finally opens here, before any setup that can throw, so the temp
# dir and child processes are cleaned up even on an early setup failure.
$Mock = $null
$script:Haru = $null
$script:HaruStartCount = 0
$ServerLog = Join-Path $Work 'haru-server.err.log'
$SseProcesses = New-Object System.Collections.Generic.List[object]
$script:AlphaAgentId = $null
$script:BetaAgentId = $null
$script:AlphaTaskId = $null
$script:BetaTaskId = $null
$script:FollowTaskId = $null
$script:WebhookTriggerId = $null
$script:ScheduleTriggerId = $null
$script:OverdueTriggerId = $null
$script:ScheduleRouteKnown = $false
try {
Set-Content -Path (Join-Path $Project 'README.md') -Value '# HARU multi-agent smoke'
git -C $Project init -q
git -C $Project config user.email 'smoke@haru.local'
git -C $Project config user.name 'HARU Smoke'
git -C $Project add .
git -C $Project commit -qm 'initial'

$AlphaModel = 'mock-agents-alpha'
$BetaModel = 'mock-agents-beta'
$Suffix = [Guid]::NewGuid().ToString('N').Substring(0, 8)
$AlphaMarker = "AGENTS_SMOKE_ALPHA_$Suffix"
$BetaMarker = "AGENTS_SMOKE_BETA_$Suffix"
$FollowMarker = "AGENTS_SMOKE_FOLLOW_$Suffix"
$WebhookMarker = "AGENTS_SMOKE_WEBHOOK_$Suffix"
$ScheduleMarker = "AGENTS_SMOKE_SCHEDULE_$Suffix"
$OverdueMarker = "AGENTS_SMOKE_OVERDUE_$Suffix"

$MockPort = Get-FreePort
$Port = Get-FreePort
$script:Base = "http://127.0.0.1:$Port"
$Token = New-RandomHex 32
$AdminToken = New-RandomHex 32
$WebhookSecret = New-RandomHex 32

$env:MOCK_PORT = "$MockPort"
$env:MOCK_ALPHA_DELAY_MS = "$AlphaDelayMs"
$env:MOCK_BETA_DELAY_MS = "$BetaDelayMs"
$env:MOCK_KEY = 'mock-key'
$env:HARU_PROVIDER_KEY = 'mock-key'
$env:HARU_API_TOKEN = $Token
$env:HARU_ADMIN_TOKEN = $AdminToken
$env:HARU_BIND_ADDR = '127.0.0.1'
$env:HARU_PORT = "$Port"
$env:HARU_DATA_DIR = $Data
$env:HARU_OUT_DIR = $OutDir
$env:HARU_ALLOWED_DIRS = $Project
$catalog = @(
    @{ id = $AlphaModel; provider = 'mock'; model = $AlphaModel; endpoint = "http://127.0.0.1:$MockPort/v1"; api_key_env = 'MOCK_KEY'; tier = 'fast'; capabilities = @('chat', 'tools') }
    @{ id = $BetaModel; provider = 'mock'; model = $BetaModel; endpoint = "http://127.0.0.1:$MockPort/v1"; api_key_env = 'MOCK_KEY'; tier = 'smart'; capabilities = @('chat', 'tools') }
)
$env:HARU_MODEL_CATALOG_JSON = $catalog | ConvertTo-Json -Depth 5 -Compress

$script:AuthHeaders = @{ Authorization = "Bearer $Token" }
$script:Haru = $null
$script:HaruStartCount = 0
$ServerLog = Join-Path $Work 'haru-server.err.log'
$SseProcesses = New-Object System.Collections.Generic.List[object]

$script:AlphaAgentId = $null
$script:BetaAgentId = $null
$script:AlphaTaskId = $null
$script:BetaTaskId = $null
$script:FollowTaskId = $null
$script:WebhookTriggerId = $null
$script:ScheduleTriggerId = $null
$script:OverdueTriggerId = $null
$script:ScheduleRouteKnown = $false

function Start-HaruServer {
    $script:HaruStartCount += 1
    $log = Join-Path $Work "haru-server.$($script:HaruStartCount).err.log"
    $script:Haru = Start-Process -FilePath $Server -WorkingDirectory $Root -WindowStyle Hidden `
        -RedirectStandardError $log -PassThru
    $healthy = $false
    for ($i = 0; $i -lt 30; $i++) {
        Start-Sleep -Seconds 1
        try {
            $health = Invoke-RestMethod -Uri "$($script:Base)/health" -TimeoutSec 2
            if ($health.ok -eq $true -or $null -ne $health.service) { $healthy = $true; break }
            $healthy = $true
            break
        } catch {
            if ($script:Haru.HasExited) {
                $tail = ''
                if (Test-Path $log) { $tail = (Get-Content $log -Tail 20 -ErrorAction SilentlyContinue) -join "`n" }
                throw "haru-server exited before health. Log tail: $tail"
            }
        }
    }
    if (-not $healthy) { throw 'health check timed out' }
}

function Stop-HaruServer {
    if ($script:Haru -and -not $script:Haru.HasExited) {
        Stop-Process -Id $script:Haru.Id -Force -ErrorAction SilentlyContinue
        try { Wait-Process -Id $script:Haru.Id -Timeout 10 -ErrorAction SilentlyContinue } catch {}
    }
    $script:Haru = $null
    # Give the listener a moment to release the port before a restart binds.
    for ($i = 0; $i -lt 10; $i++) {
        try {
            Invoke-RestMethod -Uri "$($script:Base)/health" -TimeoutSec 1 | Out-Null
            Start-Sleep -Milliseconds 500
        } catch {
            break
        }
    }
}

# ---------------------------------------------------------------------------
# Task helpers (existing /v1/tasks contract + tolerated future shapes)
# ---------------------------------------------------------------------------

function Get-AllTasks {
    $urls = @("$($script:Base)/v1/tasks")
    if ($script:AlphaAgentId) { $urls += "$($script:Base)/v1/agents/$($script:AlphaAgentId)/tasks" }
    if ($script:BetaAgentId) { $urls += "$($script:Base)/v1/agents/$($script:BetaAgentId)/tasks" }
    $urls += @(
        "$($script:Base)/v1/runs",
        "$($script:Base)/api/v1/runs"
    )
    foreach ($url in $urls) {
        $resp = Invoke-Raw 'GET' $url $script:AuthHeaders
        if (-not (Test-OkStatus $resp.Status) -or $null -eq $resp.Json) { continue }
        if ($resp.Json -is [System.Array]) { return @($resp.Json) }
        foreach ($field in @('tasks', 'runs', 'items', 'data')) {
            $list = Get-Prop $resp.Json $field
            if ($null -ne $list) { return @($list) }
        }
    }
    return @()
}

function Count-TasksMatching([string]$Marker, [string]$TriggerId = '') {
    $count = 0
    foreach ($task in @(Get-AllTasks)) {
        $text = ''
        try { $text = $task | ConvertTo-Json -Depth 6 -Compress } catch { $text = [string]$task }
        if ($Marker -and $text -like "*$Marker*") { $count += 1; continue }
        if ($TriggerId) {
            $tid = Find-Field $task @('trigger_id', 'triggerId')
            if ($tid -eq $TriggerId) { $count += 1 }
        }
    }
    return $count
}

function Get-TaskView([string]$Id, [string]$AgentId = '') {
    $urls = @()
    if ($AgentId) {
        $urls += @(
            "$($script:Base)/v1/agents/$AgentId/tasks/$Id",
            "$($script:Base)/v1/agents/$AgentId/runs/$Id"
        )
    }
    $urls += @(
        "$($script:Base)/v1/tasks/$Id",
        "$($script:Base)/v1/runs/$Id",
        "$($script:Base)/api/v1/runs/$Id"
    )
    foreach ($url in $urls) {
        $resp = Invoke-Raw 'GET' $url $script:AuthHeaders
        if ((Test-OkStatus $resp.Status) -and $null -ne $resp.Json) { return $resp.Json }
    }
    return $null
}

function Wait-TaskTerminal([string]$Id, [string]$AgentId = '', [int]$TimeoutSec = 60) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    $view = $null
    while ((Get-Date) -lt $deadline) {
        $view = Get-TaskView $Id $AgentId
        if ($null -ne $view -and (Test-TerminalStatus (Convert-Status $view))) { return $view }
        Start-Sleep -Milliseconds 500
    }
    return $view
}

function New-TaskByModel([string]$Prompt, [string]$Model) {
    $body = @{
        kind = 'pr'
        goal = $Prompt
        dir = $Project
        apply = $false
        max_turns = 4
        timeout_ms = 120000
        model = $Model
    } | ConvertTo-Json -Depth 5
    $resp = Invoke-Raw 'POST' "$($script:Base)/v1/tasks" $script:AuthHeaders $body
    if (-not (Test-OkStatus $resp.Status)) {
        throw "POST /v1/tasks ($Model) failed: status=$($resp.Status) body=$($resp.Content)"
    }
    $id = Find-Field $resp.Json @('id', 'task_id')
    if (-not $id) { throw "POST /v1/tasks ($Model) returned no task id: $($resp.Content)" }
    return $id
}

# ---------------------------------------------------------------------------
# Agent helpers (forward-compatible probing; SKIP_ROUTE when not landed)
# ---------------------------------------------------------------------------

function New-Agent([string]$Name, [string]$Slug, [string]$Model, [string]$SystemPrompt) {
    # Alias fields (model_id/prompt/instructions/description) are deliberate:
    # whichever spelling the landed route validates, it is present; strict
    # serde impls ignore unknown fields by default.
    $body = @{
        id = $Slug
        name = $Name
        slug = $Slug
        model = $Model
        model_id = $Model
        prompt = $SystemPrompt
        system_prompt = $SystemPrompt
        instructions = $SystemPrompt
        description = $SystemPrompt
        dir = $Project
    } | ConvertTo-Json -Depth 5
    $candidates = @(
        @{ Method = 'POST'; Uri = "$($script:Base)/v1/agents" }
        @{ Method = 'PUT'; Uri = "$($script:Base)/v1/agents/$Slug" }
    )
    $sawRealStatus = $null
    foreach ($candidate in $candidates) {
        $resp = Invoke-Raw $candidate.Method $candidate.Uri $script:AuthHeaders $body
        if (Test-OkStatus $resp.Status) {
            $id = Find-Field $resp.Json @('agent_id', 'agentId', 'id')
            if (-not $id) {
                # Create may return 201 with only a Location header; find
                # the agent in the list by name/slug before falling back.
                $found = Get-Agent $Slug $Name
                if ($null -ne $found) { $id = Find-Field $found @('agent_id', 'agentId', 'id', 'slug') }
            }
            if (-not $id) { $id = $Slug }
            return $id
        }
        if (-not (Test-MissingStatus $resp.Status)) { $sawRealStatus = "$($candidate.Method) $($candidate.Uri) -> $($resp.Status): $($resp.Content)" }
    }
    if ($sawRealStatus) { throw "agent create route exists but rejected the probe body: $sawRealStatus" }
    throw "SKIP_ROUTE: POST /v1/agents (also tried PUT /v1/agents/$Slug) returned 404/405"
}

function Send-AgentPrompt([string]$AgentId, [string]$Prompt, [string]$Model) {
    $baseBody = @{
        prompt = $Prompt
        goal = $Prompt
        message = $Prompt
        content = $Prompt
        dir = $Project
        model = $Model
        model_id = $Model
        agent_id = $AgentId
    }
    $candidates = @(
        @{ Uri = "$($script:Base)/v1/agents/$AgentId/prompts"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/agents/$AgentId/runs"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/agents/$AgentId/tasks"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/agents/$AgentId/prompt"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/agents/$AgentId/messages"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/agents/$AgentId/chat"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/agents/$AgentId/invoke"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/agents/$AgentId"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/runs"; Body = $baseBody }
        @{ Uri = "$($script:Base)/v1/tasks"; Body = $baseBody }
    )
    $tried = @()
    $sawOrphanSuccess = $false
    $sawRealStatus = $null
    foreach ($candidate in $candidates) {
        $tried += $candidate.Uri
        $body = $candidate.Body | ConvertTo-Json -Depth 5
        $resp = Invoke-Raw 'POST' $candidate.Uri $script:AuthHeaders $body
        if (Test-OkStatus $resp.Status) {
            $taskId = Find-Field $resp.Json @('task_id', 'taskId', 'run_id', 'runId')
            if (-not $taskId) { $taskId = Find-NestedId $resp.Json @('task', 'run', 'session') }
            if ($taskId) { return $taskId }
            # Accepted with no id in the body: find the task we just caused
            # by its unique marker prompt.
            $marker = ($Prompt -split '_')[0..2] -join '_'
            $deadline = (Get-Date).AddSeconds(5)
            while ((Get-Date) -lt $deadline) {
                foreach ($task in @(Get-AllTasks)) {
                    $text = ''
                    try { $text = $task | ConvertTo-Json -Depth 6 -Compress } catch { $text = [string]$task }
                    if ($text -like "*$marker*") {
                        $found = Find-Field $task @('id', 'task_id', 'run_id')
                        if ($found) { return $found }
                    }
                }
                Start-Sleep -Milliseconds 500
            }
            $sawOrphanSuccess = $true
            continue
        }
        if (-not (Test-MissingStatus $resp.Status)) {
            $sawRealStatus = "POST $($candidate.Uri) -> $($resp.Status): $($resp.Content)"
        }
    }
    if ($sawOrphanSuccess) {
        throw "agent prompt route accepted the prompt but no task id was returned or findable by marker (tried: $($tried -join ', '))"
    }
    if ($sawRealStatus) {
        throw "agent prompt route exists but rejected the probe body: $sawRealStatus"
    }
    throw "SKIP_ROUTE: agent prompt routes ($($tried -join ', ')) returned 404/405"
}

function Get-Agent([string]$AgentId, [string]$Name = '') {
    $resp = Invoke-Raw 'GET' "$($script:Base)/v1/agents/$AgentId" $script:AuthHeaders
    if ((Test-OkStatus $resp.Status) -and $null -ne $resp.Json) { return $resp.Json }
    $resp = Invoke-Raw 'GET' "$($script:Base)/v1/agents" $script:AuthHeaders
    if ((Test-OkStatus $resp.Status) -and $null -ne $resp.Json) {
        foreach ($field in @('agents', 'items', 'data')) {
            $list = Get-Prop $resp.Json $field
            if ($null -ne $list) {
                foreach ($agent in @($list)) {
                    $id = Find-Field $agent @('agent_id', 'id', 'slug', 'name')
                    if ($id -eq $AgentId -or ($Name -and $id -eq $Name)) { return $agent }
                    $aname = Find-Field $agent @('slug', 'name')
                    if ($Name -and $aname -eq $Name) { return $agent }
                }
            }
        }
        if ($resp.Json -is [System.Array]) {
            foreach ($agent in @($resp.Json)) {
                $id = Find-Field $agent @('agent_id', 'id', 'slug', 'name')
                if ($id -eq $AgentId -or ($Name -and $id -eq $Name)) { return $agent }
            }
        }
    }
    return $null
}

function Try-CancelTask([string]$TaskId, [string]$AgentId = '') {
    $attempts = @(
        @{ Uri = "$($script:Base)/v1/tasks/$TaskId/cancel"; Body = '{}' }
    )
    if ($AgentId) {
        $agentCancelBody = @{ task_id = $TaskId; run_id = $TaskId; id = $TaskId } | ConvertTo-Json -Compress
        $attempts += @(
            @{ Uri = "$($script:Base)/v1/agents/$AgentId/tasks/$TaskId/cancel"; Body = '{}' }
            @{ Uri = "$($script:Base)/v1/agents/$AgentId/runs/$TaskId/cancel"; Body = '{}' }
            @{ Uri = "$($script:Base)/v1/agents/$AgentId/cancel"; Body = $agentCancelBody }
        )
    }
    $attempts += @(
        @{ Uri = "$($script:Base)/v1/runs/$TaskId/abort"; Body = '{}' }
        @{ Uri = "$($script:Base)/api/v1/runs/$TaskId/abort"; Body = '{}' }
    )
    foreach ($attempt in $attempts) {
        $resp = Invoke-Raw 'POST' $attempt.Uri $script:AuthHeaders $attempt.Body
        if (Test-OkStatus $resp.Status) { return $true }
    }
    return $false
}

# ---------------------------------------------------------------------------
# SSE capture (curl.exe, query-token form -- allowed on /events routes)
# ---------------------------------------------------------------------------

function Start-SseCapture([string]$Label, [string]$TaskId, [string]$AgentId = '') {
    $urls = @()
    if ($AgentId) {
        $urls += @(
            "$($script:Base)/v1/agents/$AgentId/tasks/$TaskId/events?token=$Token",
            "$($script:Base)/v1/agents/$AgentId/runs/$TaskId/events?token=$Token"
        )
    }
    $urls += @(
        "$($script:Base)/v1/tasks/$TaskId/events?token=$Token",
        "$($script:Base)/v1/runs/$TaskId/events?token=$Token",
        "$($script:Base)/api/v1/sessions/$TaskId/events?token=$Token"
    )
    if ($AgentId) {
        # Agent-scoped stream (last resort): still per-agent isolated,
        # though it may multiplex that agent's tasks.
        $urls += "$($script:Base)/v1/agents/$AgentId/events?token=$Token"
    }
    $last = $null
    foreach ($url in $urls) {
        $file = Join-Path $Work "sse-$Label.sse"
        if (Test-Path $file) { Remove-Item $file -Force -ErrorAction SilentlyContinue }
        $proc = Start-Process -FilePath 'curl.exe' `
            -ArgumentList @('-sS', '-N', '--max-time', '120', $url, '-o', $file) `
            -WindowStyle Hidden -PassThru
        $SseProcesses.Add($proc)
        $capture = [pscustomobject]@{ Label = $Label; TaskId = $TaskId; File = $file; Process = $proc; Url = $url }
        $last = $capture
        Start-Sleep -Milliseconds 700
        if ($proc.HasExited) {
            $text = ''
            if (Test-Path $file) { $text = Get-Content $file -Raw -ErrorAction SilentlyContinue }
            if ($text -match '404|not found') { continue }
            # Stream already closed (terminal replay) -- that is usable.
            return $capture
        }
        return $capture
    }
    return $last
}

function Read-SseText($Capture) {
    if ($null -eq $Capture) { return '' }
    for ($i = 0; $i -lt 40; $i++) {
        if ($Capture.Process.HasExited) { break }
        Start-Sleep -Milliseconds 250
    }
    if (-not $Capture.Process.HasExited) {
        Stop-Process -Id $Capture.Process.Id -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path $Capture.File) {
        return [string](Get-Content $Capture.File -Raw -ErrorAction SilentlyContinue)
    }
    return ''
}

# ---------------------------------------------------------------------------
# Trigger helpers (forward-compatible probing; SKIP_ROUTE when not landed)
# ---------------------------------------------------------------------------

function New-Trigger([string]$Type, [string]$AgentId, [hashtable]$Extra) {
    $body = @{
        type = $Type
        kind = $Type
        name = "agents-smoke-$Type-$Suffix"
        dir = $Project
        enabled = $true
    }
    if ($AgentId) {
        $body['agent_id'] = $AgentId
        $body['agentId'] = $AgentId
    }
    foreach ($key in $Extra.Keys) { $body[$key] = $Extra[$key] }
    $bodyJson = $body | ConvertTo-Json -Depth 5

    $candidates = @("$($script:Base)/v1/triggers")
    if ($AgentId) { $candidates += "$($script:Base)/v1/agents/$AgentId/triggers" }
    if ($Type -eq 'webhook') { $candidates += "$($script:Base)/v1/webhooks" }
    if ($Type -eq 'schedule') { $candidates += "$($script:Base)/v1/schedules" }

    $sawRealStatus = $null
    foreach ($url in $candidates) {
        $resp = Invoke-Raw 'POST' $url $script:AuthHeaders $bodyJson
        if (Test-OkStatus $resp.Status) {
            $id = Find-Field $resp.Json @('trigger_id', 'triggerId', 'webhook_id', 'schedule_id')
            if (-not $id) { $id = Find-NestedId $resp.Json @('trigger', 'webhook', 'schedule') }
            if (-not $id) { $id = Find-Field $resp.Json @('id') }
            return [pscustomobject]@{ Id = $id; Json = $resp.Json; Route = $url }
        }
        if (-not (Test-MissingStatus $resp.Status)) {
            $sawRealStatus = "POST $url -> $($resp.Status): $($resp.Content)"
        }
    }
    if ($sawRealStatus) { throw "$Type trigger create route exists but rejected the probe body: $sawRealStatus" }
    throw "SKIP_ROUTE: POST /v1/triggers ($Type; also tried $($candidates -join ', ')) returned 404/405"
}

function Get-Trigger([string]$TriggerId, [string]$AgentId = '') {
    $urls = @()
    if ($AgentId) { $urls += "$($script:Base)/v1/agents/$AgentId/triggers/$TriggerId" }
    $urls += @(
        "$($script:Base)/v1/triggers/$TriggerId",
        "$($script:Base)/v1/webhooks/$TriggerId",
        "$($script:Base)/v1/schedules/$TriggerId"
    )
    foreach ($url in $urls) {
        $resp = Invoke-Raw 'GET' $url $script:AuthHeaders
        if ((Test-OkStatus $resp.Status) -and $null -ne $resp.Json) { return $resp.Json }
    }
    foreach ($listUrl in @("$($script:Base)/v1/triggers", "$($script:Base)/v1/webhooks")) {
        $resp = Invoke-Raw 'GET' $listUrl $script:AuthHeaders
        if (-not (Test-OkStatus $resp.Status) -or $null -eq $resp.Json) { continue }
        $items = $null
        if ($resp.Json -is [System.Array]) { $items = @($resp.Json) }
        else {
            foreach ($field in @('triggers', 'webhooks', 'items', 'data')) {
                $list = Get-Prop $resp.Json $field
                if ($null -ne $list) { $items = @($list); break }
            }
        }
        if ($null -ne $items) {
            foreach ($item in $items) {
                $id = Find-Field $item @('trigger_id', 'id')
                if ($id -eq $TriggerId) { return $item }
            }
        }
    }
    return $null
}

function Test-TriggerDisabled($Trigger) {
    if ($null -eq $Trigger) { return $false }
    $enabled = Get-Prop $Trigger 'enabled'
    if ($null -ne $enabled -and $enabled -eq $false) { return $true }
    $status = Convert-Status $Trigger
    if ($status -in @('disabled', 'paused', 'inactive') -or $status -like '*disabled*') { return $true }
    return $false
}

function Disable-Trigger([string]$TriggerId, [string]$AgentId = '') {
    $attempts = @(
        @{ Method = 'POST'; Uri = "$($script:Base)/v1/triggers/$TriggerId/disable"; Body = '{}' }
        @{ Method = 'PATCH'; Uri = "$($script:Base)/v1/triggers/$TriggerId"; Body = '{"enabled":false}' }
        @{ Method = 'PUT'; Uri = "$($script:Base)/v1/triggers/$TriggerId"; Body = '{"enabled":false}' }
        @{ Method = 'POST'; Uri = "$($script:Base)/v1/triggers/$TriggerId"; Body = '{"enabled":false}' }
    )
    if ($AgentId) {
        $attempts += @(
            @{ Method = 'POST'; Uri = "$($script:Base)/v1/agents/$AgentId/triggers/$TriggerId/disable"; Body = '{}' }
            @{ Method = 'PATCH'; Uri = "$($script:Base)/v1/agents/$AgentId/triggers/$TriggerId"; Body = '{"enabled":false}' }
        )
    }
    $attempts += @{ Method = 'DELETE'; Uri = "$($script:Base)/v1/triggers/$TriggerId"; Body = $null }
    foreach ($attempt in $attempts) {
        $resp = Invoke-Raw $attempt.Method $attempt.Uri $script:AuthHeaders $attempt.Body
        if (-not (Test-OkStatus $resp.Status)) { continue }
        # Prefer a verifiable disable; if the trigger reads back still
        # enabled, keep trying the next shape.
        $after = Get-Trigger $TriggerId $AgentId
        if ($null -eq $after -or (Test-TriggerDisabled $after)) { return $true }
    }
    return $false
}

function Resolve-WebhookFireUrls($Created, [string]$TriggerId) {
    $urls = New-Object System.Collections.Generic.List[string]
    $found = Find-Field $Created @('webhook_url', 'fire_url', 'delivery_url', 'webhook_path', 'fire_path', 'url', 'path')
    if ($found) {
        if ($found -like 'http*') {
            $urls.Add($found)
        } else {
            $path = $found
            if (-not $path.StartsWith('/')) { $path = "/$path" }
            $urls.Add("$($script:Base)$path")
        }
    }
    foreach ($candidate in @(
        "$($script:Base)/v1/triggers/$TriggerId/fire",
        "$($script:Base)/v1/triggers/$TriggerId/webhook",
        "$($script:Base)/v1/webhooks/$TriggerId",
        "$($script:Base)/webhooks/$TriggerId",
        "$($script:Base)/v1/triggers/$TriggerId"
    )) {
        if (-not $urls.Contains($candidate)) { $urls.Add($candidate) }
    }
    return @($urls.ToArray())
}

function Fire-Webhook([string]$Url, [string]$BodyRaw, [string]$SignatureHex, [string]$DeliveryId, [long]$Timestamp) {
    # Several signature header spellings at once: hub-style `sha256=<hex>`
    # under the canonical names, bare hex under X-Signature. The landed
    # route should only consult one of them. The bearer token is sent too
    # so a route that requires both auth and HMAC still accepts the fire.
    $headers = @{
        Authorization = "Bearer $Token"
        'X-Hub-Signature-256' = "sha256=$SignatureHex"
        'X-Haru-Signature' = "sha256=$SignatureHex"
        'X-Webhook-Signature' = "sha256=$SignatureHex"
        'X-Signature' = $SignatureHex
        'X-Haru-Timestamp' = "$Timestamp"
        'X-Timestamp' = "$Timestamp"
        'X-Delivery-Id' = $DeliveryId
        'X-Delivery-Timestamp' = "$Timestamp"
    }
    return Invoke-Raw 'POST' $Url $headers $BodyRaw
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

    $env:MOCK_PORT = "$MockPort"
    $Mock = Start-Process -FilePath node `
        -ArgumentList (Join-Path $PSScriptRoot 'fixtures\mock-model-agents.cjs') `
        -WindowStyle Hidden -PassThru

    $mockReady = $false
    for ($i = 0; $i -lt 20; $i++) {
        Start-Sleep -Milliseconds 500
        $probe = Invoke-Raw 'GET' "http://127.0.0.1:$MockPort/page" $null $null 2
        if ($probe.Status -ne 0) {
            $mockReady = $true
            break
        }
    }
    if (-not $mockReady) { throw 'mock model did not start' }

    Start-HaruServer

    # --- Section: health + model catalog -----------------------------------
    $healthy = $false
    for ($i = 0; $i -lt 10; $i++) {
        try {
            $health = Invoke-RestMethod -Uri "$($script:Base)/health" -TimeoutSec 2
            $healthy = ($health.ok -eq $true -or $null -ne $health.service -or $null -ne $health.gateway)
            break
        } catch {
            Start-Sleep -Seconds 1
        }
    }
    if (-not $healthy) { throw 'health check failed after server start' }
    Set-Section 'health' 'PASS'
    Pass "health (temp data dir $Data)"

    $modelsResp = Invoke-Raw 'GET' "$($script:Base)/v1/models" $script:AuthHeaders
    if (-not (Test-OkStatus $modelsResp.Status)) {
        throw "GET /v1/models failed: status=$($modelsResp.Status) body=$($modelsResp.Content)"
    }
    $modelIds = @()
    $modelList = Get-Prop $modelsResp.Json 'models'
    if ($null -ne $modelList) {
        foreach ($m in @($modelList)) {
            $mid = Find-Field $m @('id', 'model')
            if ($mid) { $modelIds += $mid }
        }
    }
    if ($modelIds -notcontains $AlphaModel -or $modelIds -notcontains $BetaModel) {
        throw "model catalog missing alpha/beta mocks: $($modelIds -join ',')"
    }
    Pass "models=$($modelIds -join ',')"

    # --- Section: agents (create two, different models/prompts) ----------
    $agentMode = $false
    try {
        $script:AlphaAgentId = New-Agent 'agents-smoke-alpha' "agents-smoke-alpha-$Suffix" $AlphaModel `
            "You are the alpha smoke agent. Answer briefly and include the caller's marker verbatim."
        $script:BetaAgentId = New-Agent 'agents-smoke-beta' "agents-smoke-beta-$Suffix" $BetaModel `
            "You are the beta smoke agent. Answer briefly and include the caller's marker verbatim."
        $agentMode = $true
        Set-Section 'agents' 'PASS' "alpha=$($script:AlphaAgentId) ($AlphaModel) beta=$($script:BetaAgentId) ($BetaModel)"
    } catch {
        if ($_.Exception.Message -like 'SKIP_ROUTE:*') {
            $script:AlphaAgentId = $null
            $script:BetaAgentId = $null
            Skip-Section 'agents' $_.Exception.Message
            Write-Output ' agents fallback: isolation section will use POST /v1/tasks with per-agent models'
        } else {
            throw
        }
    }

    # --- Section: isolation (prompts, SSE isolation, cancel one) ----------
    $betaPrompt = "$BetaMarker : reply with this marker and a one-line summary."
    $alphaPrompt = "$AlphaMarker : reply with this marker and a one-line summary."
    $isolationRunnable = $true
    try {
        if ($agentMode) {
            # Beta first: it is the slow one, so it is still in flight when
            # alpha completes and gets cancelled below.
            $script:BetaTaskId = Send-AgentPrompt $script:BetaAgentId $betaPrompt $BetaModel
            $script:AlphaTaskId = Send-AgentPrompt $script:AlphaAgentId $alphaPrompt $AlphaModel
        } else {
            $script:BetaTaskId = New-TaskByModel $betaPrompt $BetaModel
            $script:AlphaTaskId = New-TaskByModel $alphaPrompt $AlphaModel
        }
    } catch {
        if ($_.Exception.Message -like 'SKIP_ROUTE:*') {
            Skip-Section 'isolation' $_.Exception.Message
            $isolationRunnable = $false
            $script:AlphaTaskId = $null
            $script:BetaTaskId = $null
        } else {
            throw
        }
    }
    if ($isolationRunnable) {
    Pass "tasks alpha=$($script:AlphaTaskId) beta=$($script:BetaTaskId) mode=$(if ($agentMode) { 'agents' } else { 'tasks-fallback' })"

    $alphaAgentForEvents = if ($agentMode) { $script:AlphaAgentId } else { '' }
    $betaAgentForEvents = if ($agentMode) { $script:BetaAgentId } else { '' }
    $sseAlpha = Start-SseCapture 'alpha' $script:AlphaTaskId $alphaAgentForEvents
    $sseBeta = Start-SseCapture 'beta' $script:BetaTaskId $betaAgentForEvents

    $alphaView = Wait-TaskTerminal $script:AlphaTaskId $alphaAgentForEvents 60
    if ($null -eq $alphaView) { throw "alpha task $($script:AlphaTaskId) never appeared" }
    $alphaStatus = Convert-Status $alphaView
    if ($alphaStatus -ne 'completed') {
        throw "alpha task did not complete (status=$alphaStatus error=$(Get-Prop $alphaView 'error'))"
    }
    Pass 'alpha completed'

    $betaViewNow = Get-TaskView $script:BetaTaskId $betaAgentForEvents
    $betaStatusNow = if ($null -ne $betaViewNow) { Convert-Status $betaViewNow } else { '' }
    if ($betaStatusNow -eq 'completed') {
        throw "beta task completed before alpha finished -- slow/fast model split did not hold (beta delay $($BetaDelayMs)ms vs alpha $($AlphaDelayMs)ms)"
    }
    Pass "beta still in flight when alpha finished (status=$(if ($betaStatusNow) { $betaStatusNow } else { 'unknown' }))"

    $cancelled = Try-CancelTask $script:BetaTaskId $betaAgentForEvents
    if (-not $cancelled) {
        throw "cancel route for beta task $($script:BetaTaskId) missing/failed (tried /v1/tasks/:id/cancel and agent/run variants)"
    }
    Pass 'cancel accepted for beta'

    $betaView = Wait-TaskTerminal $script:BetaTaskId $betaAgentForEvents 60
    $betaStatus = if ($null -ne $betaView) { Convert-Status $betaView } else { '' }
    if ($betaStatus -ne 'cancelled') {
        throw "beta task did not end cancelled (status=$betaStatus)"
    }
    Pass 'beta cancelled'

    # The other agent must keep working after the cancel.
    $followPrompt = "$FollowMarker : reply with this marker and a one-line summary."
    if ($agentMode) {
        $script:FollowTaskId = Send-AgentPrompt $script:AlphaAgentId $followPrompt $AlphaModel
    } else {
        $script:FollowTaskId = New-TaskByModel $followPrompt $AlphaModel
    }
    $followView = Wait-TaskTerminal $script:FollowTaskId $alphaAgentForEvents 60
    $followStatus = if ($null -ne $followView) { Convert-Status $followView } else { '' }
    if ($followStatus -ne 'completed') {
        throw "alpha follow-up after beta cancel did not complete (status=$followStatus)"
    }
    Pass 'alpha continues after beta cancel (follow-up completed)'

    # SSE isolation: each stream carries only its own model and its own
    # terminal outcome, and neither stream mentions the other agent's task.
    $sseAlphaText = Read-SseText $sseAlpha
    $sseBetaText = Read-SseText $sseBeta
    if ($sseAlphaText -notmatch 'event:') { throw "alpha SSE captured nothing usable: $sseAlphaText" }
    if ($sseBetaText -notmatch 'event:') { throw "beta SSE captured nothing usable: $sseBetaText" }
    if ($sseAlphaText -notmatch [regex]::Escape($AlphaModel)) { throw "alpha SSE does not carry its own model ($AlphaModel): $sseAlphaText" }
    if ($sseBetaText -notmatch [regex]::Escape($BetaModel)) { throw "beta SSE does not carry its own model ($BetaModel): $sseBetaText" }
    if ($sseAlphaText -match [regex]::Escape($BetaModel)) { throw "beta model leaked into alpha SSE stream" }
    if ($sseBetaText -match [regex]::Escape($AlphaModel)) { throw "alpha model leaked into beta SSE stream" }
    if ($sseAlphaText -match [regex]::Escape($BetaMarker) -or $sseBetaText -match [regex]::Escape($AlphaMarker)) {
        throw "prompt marker leaked across SSE streams"
    }
    if ($sseAlphaText -notmatch 'event: done') { throw "alpha SSE missing terminal done event: $sseAlphaText" }
    if ($sseBetaText -notmatch 'event: done') { throw "beta SSE missing terminal done event: $sseBetaText" }
    if ($sseAlphaText -match '"message"\s*:\s*"cancelled"' -and $sseAlphaText -notmatch '"message"\s*:\s*"completed"') {
        throw "alpha SSE ended cancelled instead of completed"
    }
    if ($sseBetaText -match '"message"\s*:\s*"completed"') { throw "beta SSE ended completed instead of cancelled" }
    Pass 'SSE isolated per agent (own model + own terminal event only)'

    # Marker round-trip through the answer/summary where the view exposes it.
    foreach ($pair in @(
        @{ View = $alphaView; Marker = $AlphaMarker; Label = 'alpha' }
        @{ View = $followView; Marker = $FollowMarker; Label = 'follow-up' }
    )) {
        $summary = Get-Prop $pair.View 'summary'
        if ($summary -and [string]$summary -notmatch [regex]::Escape($pair.Marker)) {
            # The summary is capped at 600 chars; fall back to the artifact
            # before declaring the marker lost.
            $taskIdForPair = if ($pair.Label -eq 'alpha') { $script:AlphaTaskId } else { $script:FollowTaskId }
            $art = Invoke-Raw 'GET' "$($script:Base)/v1/tasks/$taskIdForPair/artifact" $script:AuthHeaders
            if (-not (Test-OkStatus $art.Status) -or $art.Content -notmatch [regex]::Escape($pair.Marker)) {
                throw "$($pair.Label) answer does not carry its marker (summary: $summary)"
            }
        }
    }
    Pass 'markers round-tripped through agent answers'
    Set-Section 'isolation' 'PASS' "mode=$(if ($agentMode) { 'agents' } else { 'tasks-fallback (POST /v1/tasks per-model)' })"
    }

    # --- Section: webhook trigger (HMAC) ------------------------------------
    try {
        $agentForTrigger = if ($agentMode) { $script:AlphaAgentId } else { '' }
        $extra = @{
            secret = $WebhookSecret
            hmac_secret = $WebhookSecret
            signing_secret = $WebhookSecret
            prompt = "$WebhookMarker : webhook smoke prompt, reply with this marker."
            goal = "$WebhookMarker : webhook smoke prompt, reply with this marker."
            model = $AlphaModel
            event = 'smoke.webhook'
            description = 'agents smoke webhook trigger'
        }
        $created = New-Trigger 'webhook' $agentForTrigger $extra
        $script:WebhookTriggerId = $created.Id
        if (-not $script:WebhookTriggerId) {
            # Some shapes return only the delivery URL (whose last segment
            # is the trigger/routing id) and no id field.
            $onlyUrl = Find-Field $created.Json @('webhook_url', 'fire_url', 'delivery_url', 'webhook_path', 'url', 'path')
            if ($onlyUrl) {
                $script:WebhookTriggerId = ($onlyUrl.TrimEnd('/') -split '/')[-1]
            }
        }
        if (-not $script:WebhookTriggerId) {
            throw "webhook trigger create succeeded via $($created.Route) but returned neither a trigger id nor a delivery URL"
        }
        $fireUrls = Resolve-WebhookFireUrls $created.Json $script:WebhookTriggerId

        $webhookBody = @{
            event = 'smoke.webhook'
            goal = "$WebhookMarker : webhook smoke prompt, reply with this marker."
            prompt = "$WebhookMarker : webhook smoke prompt, reply with this marker."
        } | ConvertTo-Json -Compress
        $validSig = Get-HmacSha256Hex $WebhookSecret $webhookBody
        $deliveryId = [Guid]::NewGuid().ToString()
        $timestamp = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()

        $validResp = $null
        $chosenUrl = $null
        foreach ($url in $fireUrls) {
            $candidate = Fire-Webhook $url $webhookBody $validSig $deliveryId $timestamp
            if (Test-MissingStatus $candidate.Status) { continue }
            $validResp = $candidate
            $chosenUrl = $url
            break
        }
        if ($null -eq $validResp) {
            throw "SKIP_ROUTE: webhook fire routes ($($fireUrls -join ', ')) returned 404/405"
        }
        if (-not (Test-OkStatus $validResp.Status)) {
            throw "valid HMAC webhook fire rejected: status=$($validResp.Status) body=$($validResp.Content)"
        }
        Pass "webhook valid fire accepted ($($validResp.Status) via $chosenUrl)"

        $deadline = (Get-Date).AddSeconds(25)
        $webhookCount = 0
        while ((Get-Date) -lt $deadline) {
            $webhookCount = Count-TasksMatching $WebhookMarker $script:WebhookTriggerId
            # Tasks created by a trigger may not echo our prompt marker;
            # a task id returned by the fire that now exists also counts.
            if ($webhookCount -ge 1) { break }
            $fireTaskId = Find-Field $validResp.Json @('task_id', 'run_id')
            if (-not $fireTaskId) { $fireTaskId = Find-NestedId $validResp.Json @('task', 'run') }
            if ($fireTaskId -and $null -ne (Get-TaskView $fireTaskId '')) { $webhookCount = 1; break }
            Start-Sleep -Milliseconds 500
        }
        if ($webhookCount -lt 1) { throw 'valid webhook fire did not create a task within 25s' }
        Pass 'webhook valid fire created a task'

        # Invalid signature: must be rejected and must not create a task.
        $badSig = '0' * 64
        $badResp = Fire-Webhook $chosenUrl $webhookBody $badSig ([Guid]::NewGuid().ToString()) ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())
        if ($badResp.Status -notin @(401, 403)) {
            throw "invalid-signature webhook fire expected 401/403, got $($badResp.Status): $($badResp.Content)"
        }
        Start-Sleep -Seconds 2
        $afterBad = Count-TasksMatching $WebhookMarker $script:WebhookTriggerId
        if ($afterBad -ne $webhookCount) {
            throw "invalid-signature webhook fire changed task count ($webhookCount -> $afterBad)"
        }
        Pass "webhook invalid signature rejected ($($badResp.Status), no task)"

        # Replay: the exact valid request again (same body, signature,
        # delivery id and timestamp) must be rejected as a duplicate.
        $replayResp = Fire-Webhook $chosenUrl $webhookBody $validSig $deliveryId $timestamp
        if ($replayResp.Status -notin @(401, 409)) {
            throw "replayed webhook fire expected 401/409, got $($replayResp.Status): $($replayResp.Content)"
        }
        Start-Sleep -Seconds 2
        $afterReplay = Count-TasksMatching $WebhookMarker $script:WebhookTriggerId
        if ($afterReplay -ne $webhookCount) {
            throw "replayed webhook fire created a second task ($webhookCount -> $afterReplay)"
        }
        Pass "webhook replay rejected ($($replayResp.Status), no second task)"
        Set-Section 'webhook' 'PASS' "trigger=$($script:WebhookTriggerId) fire=$chosenUrl"
    } catch {
        if ($_.Exception.Message -like 'SKIP_ROUTE:*') {
            Skip-Section 'webhook' $_.Exception.Message
        } else {
            throw
        }
    }

    # --- Section: schedule trigger (one per interval, then disable) -------
    try {
        $agentForTrigger = if ($agentMode) { $script:AlphaAgentId } else { '' }
        $schedExtra = @{
            interval_seconds = 5
            interval_secs = 5
            every_seconds = 5
            every_secs = 5
            period_seconds = 5
            interval_ms = 5000
            prompt = "$ScheduleMarker : scheduled smoke prompt, reply with this marker."
            goal = "$ScheduleMarker : scheduled smoke prompt, reply with this marker."
            model = $AlphaModel
            description = 'agents smoke schedule trigger'
        }
        $created = New-Trigger 'schedule' $agentForTrigger $schedExtra
        $script:ScheduleTriggerId = $created.Id
        if (-not $script:ScheduleTriggerId) {
            throw "schedule trigger create succeeded via $($created.Route) but returned no trigger id"
        }
        $script:ScheduleRouteKnown = $true

        $deadline = (Get-Date).AddSeconds(25)
        $schedCount = 0
        while ((Get-Date) -lt $deadline) {
            $schedCount = Count-TasksMatching $ScheduleMarker $script:ScheduleTriggerId
            if ($schedCount -ge 1) { break }
            Start-Sleep -Milliseconds 500
        }
        if ($schedCount -lt 1) { throw 'schedule trigger did not fire within 25s (interval 5s)' }
        if ($schedCount -ne 1) { throw "schedule storm on first observation: $schedCount tasks already exist for one interval" }
        Pass 'schedule fired exactly one task for its interval'

        $disabled = Disable-Trigger $script:ScheduleTriggerId $agentForTrigger
        if (-not $disabled) {
            throw "could not disable schedule trigger $($script:ScheduleTriggerId) (tried POST disable/PATCH/PUT/DELETE shapes)"
        }
        Pass 'schedule trigger disabled'

        Start-Sleep -Seconds 7
        $afterDisable = Count-TasksMatching $ScheduleMarker $script:ScheduleTriggerId
        if ($afterDisable -ne 1) {
            throw "schedule kept firing after disable ($afterDisable tasks, expected 1)"
        }
        Pass 'no schedule tasks after disable (>1 interval)'
        Set-Section 'schedule' 'PASS' "trigger=$($script:ScheduleTriggerId) interval=5s"
    } catch {
        if ($_.Exception.Message -like 'SKIP_ROUTE:*') {
            Skip-Section 'schedule' $_.Exception.Message
        } else {
            throw
        }
    }

    # --- Section: restart persistence + overdue schedule -------------------
    try {
        $preRestartTaskIds = @($script:AlphaTaskId, $script:BetaTaskId, $script:FollowTaskId) | Where-Object { $_ }
        $preRestartStatuses = @{}
        foreach ($tid in $preRestartTaskIds) {
            $view = Get-TaskView $tid ''
            if ($null -ne $view) { $preRestartStatuses[$tid] = Convert-Status $view }
        }

        # Overdue probe: an enabled 6s schedule created just before the
        # server stops, so its next tick falls while the server is down.
        $overdueSkipNote = $null
        if ($script:ScheduleRouteKnown) {
            try {
                $agentForTrigger = if ($agentMode) { $script:AlphaAgentId } else { '' }
                $od = New-Trigger 'schedule' $agentForTrigger @{
                    interval_seconds = 6
                    interval_secs = 6
                    every_seconds = 6
                    every_secs = 6
                    period_seconds = 6
                    interval_ms = 6000
                    prompt = "$OverdueMarker : overdue smoke prompt, reply with this marker."
                    goal = "$OverdueMarker : overdue smoke prompt, reply with this marker."
                    model = $AlphaModel
                    description = 'agents smoke overdue schedule trigger'
                }
                $script:OverdueTriggerId = $od.Id
                if (-not $script:OverdueTriggerId) { throw 'overdue schedule trigger create returned no id' }
            } catch {
                if ($_.Exception.Message -like 'SKIP_ROUTE:*') {
                    $overdueSkipNote = $_.Exception.Message
                    Write-Output "SKIP restart.overdue-create $($overdueSkipNote)"
                } else {
                    throw
                }
            }
        } else {
            Write-Output 'SKIP restart.overdue-create schedule routes not present (POST /v1/triggers schedule)'
        }

        $downSince = Get-Date
        Stop-HaruServer
        if ($script:OverdueTriggerId) {
            # Stay down past the 6s interval so the schedule is overdue
            # by the time the server comes back.
            $until = $downSince.AddSeconds(8)
            while ((Get-Date) -lt $until) { Start-Sleep -Milliseconds 500 }
            Write-Output ' server stayed down past the overdue interval (8s)'
        } else {
            Start-Sleep -Seconds 1
        }
        Start-HaruServer
        Pass 'server restarted on the same data dir'

        foreach ($tid in $preRestartTaskIds) {
            $view = Get-TaskView $tid ''
            if ($null -eq $view) { throw "task $tid missing after restart (data dir not persisted?)" }
            if ($preRestartStatuses.ContainsKey($tid) -and $preRestartStatuses[$tid]) {
                $now = Convert-Status $view
                if ($now -ne $preRestartStatuses[$tid] -and -not ($now -eq 'failed' -and $preRestartStatuses[$tid] -in @('queued', 'running'))) {
                    # queued/running tasks interrupted by the stop are the
                    # documented exception; terminal states must not drift.
                    if ($preRestartStatuses[$tid] -in @('completed', 'cancelled', 'failed')) {
                        throw "task $tid status drifted across restart ($($preRestartStatuses[$tid]) -> $now)"
                    }
                }
            }
        }
        Pass 'tasks persisted across restart'

        if ($agentMode) {
            $alphaAfter = Get-Agent $script:AlphaAgentId 'agents-smoke-alpha'
            if ($null -eq $alphaAfter) { throw "alpha agent $($script:AlphaAgentId) missing after restart" }
            $betaAfter = Get-Agent $script:BetaAgentId 'agents-smoke-beta'
            if ($null -eq $betaAfter) { throw "beta agent $($script:BetaAgentId) missing after restart" }
            Pass 'agents persisted across restart'
        } else {
            Write-Output 'SKIP restart.agents-persist POST /v1/agents route not present'
        }

        $knownTriggerIds = @($script:WebhookTriggerId, $script:ScheduleTriggerId, $script:OverdueTriggerId) | Where-Object { $_ }
        if ($knownTriggerIds.Count -gt 0) {
            foreach ($triggerIdToCheck in $knownTriggerIds) {
                $triggerAfter = Get-Trigger $triggerIdToCheck ''
                if ($null -eq $triggerAfter) { throw "trigger $triggerIdToCheck missing after restart" }
            }
            Pass 'triggers persisted across restart'
        } else {
            Write-Output 'SKIP restart.triggers-persist POST /v1/triggers route not present'
        }

        if ($script:OverdueTriggerId) {
            $deadline = (Get-Date).AddSeconds(20)
            $overdueCount = 0
            while ((Get-Date) -lt $deadline) {
                $overdueCount = Count-TasksMatching $OverdueMarker $script:OverdueTriggerId
                if ($overdueCount -ge 1) { break }
                Start-Sleep -Milliseconds 500
            }
            if ($overdueCount -lt 1) { throw 'overdue schedule did not fire within 20s of restart' }
            if ($overdueCount -ne 1) { throw "overdue schedule fired $overdueCount times on restart (catch-up storm)" }
            Pass 'overdue schedule fired exactly once after restart'

            $agentForTrigger = if ($agentMode) { $script:AlphaAgentId } else { '' }
            $disabled = Disable-Trigger $script:OverdueTriggerId $agentForTrigger
            if (-not $disabled) { throw "could not disable overdue trigger $($script:OverdueTriggerId) after restart" }
            Start-Sleep -Seconds 8
            $overdueAfter = Count-TasksMatching $OverdueMarker $script:OverdueTriggerId
            if ($overdueAfter -ne 1) {
                throw "overdue schedule kept firing after post-restart disable ($overdueAfter tasks, expected 1)"
            }
            Pass 'overdue schedule quiet after disable (no catch-up storm)'
        } elseif (-not $overdueSkipNote) {
            Write-Output 'SKIP restart.overdue-schedule schedule routes not present (POST /v1/triggers schedule)'
        }

        Set-Section 'restart' 'PASS' 'same-data-dir restart'
    } catch {
        if ($_.Exception.Message -like 'SKIP_ROUTE:*') {
            Skip-Section 'restart' $_.Exception.Message
        } else {
            throw
        }
    }

    # --- Summary -------------------------------------------------------------
    foreach ($name in $script:Sections.Keys) {
        Write-Output "SECTION $name=$($script:Sections[$name])"
    }
    $skipped = @($script:Sections.Keys | Where-Object { $script:Sections[$_] -ne 'PASS' })
    if ($skipped.Count -gt 0) {
        Write-Output "sections skipped (routes not landed yet): $($skipped -join ', ')"
    } else {
        Write-Output 'all sections ran (no skips)'
    }
} finally {
    foreach ($proc in $SseProcesses) {
        if ($proc -and -not $proc.HasExited) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
    }
    if ($script:Haru -and -not $script:Haru.HasExited) {
        Stop-Process -Id $script:Haru.Id -Force -ErrorAction SilentlyContinue
    }
    if ($Mock -and -not $Mock.HasExited) {
        Stop-Process -Id $Mock.Id -Force -ErrorAction SilentlyContinue
    }
    if ($KeepTemp) {
        Write-Output "Temp kept: $Work (server log: $ServerLog)"
    } else {
        # Child-process file handles can lag the kill on Windows; retry a
        # few times instead of silently leaking the temp tree.
        $removedTemp = $false
        for ($attempt = 0; $attempt -lt 5 -and -not $removedTemp; $attempt++) {
            try {
                Remove-Item $Work -Recurse -Force -ErrorAction Stop
                $removedTemp = $true
            } catch {
                Start-Sleep -Milliseconds 500
            }
        }
        if (-not $removedTemp) {
            Write-Output "WARN could not fully remove temp dir $Work (left for manual cleanup)"
        }
    }
}

# Only reached when the try block completed: a thrown assertion above runs
# the finally cleanup and propagates, so this line is the success signal.
Write-Output 'PRODUCTION SMOKE OK'
