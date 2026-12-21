# Headless smoke test: gateway, runtime model gate, profile, agents, tasks and
# orchestration. Uses a deterministic local mock model; no provider key needed.
#
#   cargo build -p haru-server
#   pwsh scripts/smoke-headless-orchestration.ps1
#
# Optional: -Server <path to haru-server.exe>

param(
    [string]$Server = ''
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
if (-not $Server) {
    $Server = Join-Path $Root 'target\debug\haru-server.exe'
}
if (-not (Test-Path $Server)) {
    throw "haru-server not found at $Server. Run: cargo build -p haru-server"
}

$Work = Join-Path $env:TEMP 'haru-headless-smoke'
$Project = Join-Path $Work 'project'
$Data = Join-Path $Work 'data'
$Out = Join-Path $Work 'out'
Remove-Item $Work -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $Project, $Data, $Out | Out-Null
Set-Content -Path (Join-Path $Project 'README.md') -Value '# HARU headless smoke'
git -C $Project init -q
git -C $Project config user.email 'test@haru.local'
git -C $Project config user.name 'HARU Smoke'
git -C $Project add .
git -C $Project commit -qm 'initial'

$MockPort = 18081
$Port = 18084
$Mock = Start-Process -FilePath node `
    -ArgumentList (Join-Path $PSScriptRoot 'fixtures\mock-model.cjs') `
    -WindowStyle Hidden -PassThru
Start-Sleep -Seconds 2

$Token = -join ((1..64) | ForEach-Object { '{0:x}' -f (Get-Random -Maximum 16) })
$AdminToken = -join ((1..64) | ForEach-Object { '{0:x}' -f (Get-Random -Maximum 16) })
$Catalog = '[{"id":"mock-smart","provider":"mock","model":"mock-smart","endpoint":"http://127.0.0.1:18081/v1","api_key_env":"MOCK_KEY","tier":"smart","capabilities":["chat","tools","reasoning","coding"],"input_cost_per_mtok":0.27,"output_cost_per_mtok":1.1},{"id":"mock-fast","provider":"mock","model":"mock-fast","endpoint":"http://127.0.0.1:18081/v1","api_key_env":"MOCK_KEY","tier":"fast","capabilities":["chat","tools"]}]'
$env:HARU_API_TOKEN = $Token
$env:HARU_ADMIN_TOKEN = $AdminToken
$env:HARU_MODEL_CATALOG_JSON = $Catalog
$env:MOCK_KEY = 'mock-key'
$env:HARU_PROVIDER_KEY = 'mock-key'
$env:HARU_BIND_ADDR = '127.0.0.1'
$env:HARU_PORT = "$Port"
$env:HARU_DATA_DIR = $Data
$env:HARU_OUT_DIR = $Out

$Haru = Start-Process -FilePath $Server -WorkingDirectory $Root -WindowStyle Hidden -PassThru
try {
    $Healthy = $false
    for ($i = 0; $i -lt 30; $i++) {
        Start-Sleep -Seconds 1
        try {
            $Health = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/health" -TimeoutSec 2
            $Healthy = $true
            break
        } catch {
            if ($Haru.HasExited) { throw 'haru-server exited before health' }
        }
    }
    if (-not $Healthy) { throw 'health check timed out' }
    Write-Output "PASS health gateway=$($Health.gateway) orchestrator=$($Health.orchestrator) profile=$($Health.profile) admin=$($Health.admin_auth)"

    $Headers = @{ Authorization = "Bearer $Token" }
    $AdminHeaders = @{ Authorization = "Bearer $AdminToken" }

    $Models = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/models" -Headers $Headers
    if ($Models.models.Count -ne 2) { throw 'expected two catalog models' }
    Write-Output "PASS models=$($Models.models.id -join ',')"

    try {
        Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/models" -TimeoutSec 3 | Out-Null
        throw 'unauthenticated request unexpectedly succeeded'
    } catch {
        if ($_.Exception.Message -like '*unexpectedly*') { throw }
        Write-Output 'PASS auth required'
    }

    $Profile = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/profile" -Headers $Headers
    if ($Profile.name -ne 'Vanta') { throw 'expected the default Vanta profile' }
    $Updated = Invoke-RestMethod -Method Put -Uri "http://127.0.0.1:$Port/v1/profile" `
        -Headers $Headers -ContentType 'application/json' `
        -Body (@{ verbosity = 'concise' } | ConvertTo-Json)
    if ($Updated.verbosity -ne 'concise') { throw 'profile update was not applied' }
    Write-Output "PASS profile=$($Profile.name) verbosity=$($Updated.verbosity)"

    $Agents = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/agents" -Headers $Headers
    if ($Agents.agents.Count -ne 12) { throw 'expected 12 agents' }
    Write-Output "PASS agents=$($Agents.agents.Count)"

    $Plan = Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$Port/v1/plans" `
        -Headers $Headers -ContentType 'application/json' `
        -Body (@{ goal = 'Add a search agent'; kind = 'feature' } | ConvertTo-Json)
    if ($Plan.summary.total -ne 7) { throw 'expected a seven item feature plan' }
    Write-Output "PASS plan_total=$($Plan.summary.total) ready=$($Plan.ready -join ',')"

    $Registered = Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$Port/v1/admin/models" `
        -Headers $AdminHeaders -ContentType 'application/json' `
        -Body (@{
            id = 'runtime-mock'
            provider = 'mock'
            model = 'runtime-mock'
            endpoint = 'http://127.0.0.1:18081/v1'
            tier = 'fast'
            capabilities = @('chat', 'tools')
            api_key = 'runtime-key'
        } | ConvertTo-Json -Depth 5)
    if (-not $Registered.key_configured -or -not $Registered.key_persisted) {
        throw 'runtime model key state is wrong'
    }
    try {
        Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$Port/v1/admin/models" `
            -Headers $Headers -ContentType 'application/json' `
            -Body (@{
                id = 'denied'
                provider = 'mock'
                model = 'denied'
                endpoint = 'http://127.0.0.1:18081/v1'
                tier = 'fast'
            } | ConvertTo-Json -Depth 5) | Out-Null
        throw 'the task token changed the model catalog'
    } catch {
        if ($_.Exception.Message -like '*changed the model catalog*') { throw }
        Write-Output 'PASS admin_auth_separate'
    }
    $RegistryFile = Get-Content (Join-Path $Data 'models.json') -Raw
    if ($RegistryFile -like '*runtime-key*') { throw 'runtime key leaked to models.json' }
    $KeyFile = Get-Content (Join-Path $Data 'model_keys.json') -Raw
    if ($KeyFile -like '*runtime-key*') { throw 'runtime key leaked to model_keys.json' }
    Write-Output 'PASS runtime_model key_encrypted_at_rest'

    $Chat = Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$Port/v1/chat/completions" `
        -Headers $Headers -ContentType 'application/json' `
        -Body (@{
            model = 'runtime-mock'
            messages = @(@{ role = 'user'; content = 'hello' })
            max_tokens = 32
        } | ConvertTo-Json -Depth 6)
    if ($Chat.model -ne 'runtime-mock') { throw 'gateway did not route the runtime model' }
    Write-Output "PASS gateway_proxy=$($Chat.model)"

    $Usage = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/usage" -Headers $Headers
    if ($Usage.totals.requests -lt 1) { throw 'expected usage to be recorded' }
    Write-Output "PASS usage_requests=$($Usage.totals.requests)"

    $Removed = Invoke-RestMethod -Method Delete -Uri "http://127.0.0.1:$Port/v1/admin/models/runtime-mock" -Headers $AdminHeaders
    if (-not $Removed.removed) { throw 'runtime model was not removed' }
    Write-Output 'PASS runtime_model_removed'

    $Task = Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$Port/v1/tasks" `
        -Headers $Headers -ContentType 'application/json' `
        -Body (@{
            kind = 'edit'
            goal = 'Create hello.md with one line.'
            dir = $Project
            apply = $true
            max_turns = 4
            timeout_ms = 120000
            model = 'mock-fast'
            verify_command = 'type hello.md'
        } | ConvertTo-Json -Depth 5)
    $View = $null
    for ($i = 0; $i -lt 60; $i++) {
        Start-Sleep -Seconds 2
        $View = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/tasks/$($Task.id)" -Headers $Headers
        if ($View.status -in @('completed', 'failed', 'cancelled', 'timed_out')) { break }
    }
    if ($View.status -ne 'completed') { throw "task failed: $($View.error)" }
    Write-Output "PASS task turns=$($View.turns) tools=$($View.tool_calls) verified=$($View.verification.passed)"

    $Orch = Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$Port/v1/orchestrations" `
        -Headers $Headers -ContentType 'application/json' `
        -Body (@{
            goal = 'Add a search agent and document it.'
            kind = 'feature'
            dir = $Project
            apply = $true
            max_parallel = 2
            max_turns = 4
            timeout_ms = 180000
            model = 'mock-smart'
        } | ConvertTo-Json -Depth 5)
    $Run = $null
    for ($i = 0; $i -lt 120; $i++) {
        Start-Sleep -Seconds 2
        $Run = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/orchestrations/$($Orch.id)" -Headers $Headers
        if ($Run.status -in @('completed', 'failed', 'cancelled')) { break }
    }
    if ($Run.status -ne 'completed') { throw "orchestration failed: $($Run.error)" }
    if ($Run.summary.done -ne $Run.summary.total) { throw 'not every work item finished' }
    if (-not $Run.report) { throw 'orchestration has no report' }
    Write-Output "PASS orchestration done=$($Run.summary.done)/$($Run.summary.total) events=$($Run.events.Count)"

    $Runs = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/v1/orchestrations" -Headers $Headers
    if (-not ($Runs | Where-Object { $_.id -eq $Orch.id })) { throw 'orchestration list is missing the run' }
    Write-Output "PASS orchestration_list=$($Runs.Count)"
    Write-Output 'SMOKE OK'
} finally {
    if ($Haru -and -not $Haru.HasExited) { Stop-Process -Id $Haru.Id -Force -ErrorAction SilentlyContinue }
    if ($Mock -and -not $Mock.HasExited) { Stop-Process -Id $Mock.Id -Force -ErrorAction SilentlyContinue }
}
