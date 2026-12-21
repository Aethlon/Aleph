function /ssh {
  $hostsPath = "$HOME\.haru\ssh_hosts.json"
  $hosts = @()
  if (Test-Path $hostsPath) {
    $hosts = Get-Content $hostsPath -Raw | ConvertFrom-Json
  }
  if ($args.Count -eq 0) {
    Write-Host "Usage: /ssh <label or host>" -ForegroundColor Yellow
    if ($hosts.Count -gt 0) {
      Write-Host "Saved SSH Hosts:" -ForegroundColor Cyan
      foreach ($h in $hosts) {
        Write-Host "  - $($h.label) ($($h.user)@$($h.host):$($h.port))" -ForegroundColor Gray
      }
    } else {
      Write-Host "No saved hosts found. Add hosts in the SSH connections tab first!" -ForegroundColor DarkGray
    }
    return
  }
  $query = $args[0].ToLower()
  $match = $null
  foreach ($h in $hosts) {
    if ($h.label.ToLower() -eq $query -or $h.host.ToLower() -eq $query -or $h.label.ToLower().Replace(" ", "-") -eq $query) {
      $match = $h
      break
    }
  }
  if (-not $match) {
    foreach ($h in $hosts) {
      if ($h.label.ToLower() -like "*$query*" -or $h.host.ToLower() -like "*$query*") {
        $match = $h
        break
      }
    }
  }
  if (-not $match) {
    if ($query -match '^[a-zA-Z0-9.-]+$') {
      Write-Host "No saved host found for '$query'. Connecting directly..." -ForegroundColor Yellow
      ssh.exe $args[0]
      return
    }
    Write-Host "Host '$query' not found." -ForegroundColor Red
    return
  }
  $user = $match.user
  $ssh_host = $match.host
  $port = $match.port
  $useKey = $match.useKey
  $keyPath = $match.keyPath
  if ($useKey -and $keyPath) {
    if ($keyPath.StartsWith("~")) {
      $keyPath = $keyPath.Replace("~", $HOME)
    }
    Write-Host "Connecting to $($match.label) ($user@$ssh_host) using key $keyPath..." -ForegroundColor Green
    ssh.exe -i $keyPath -p $port "$user@$ssh_host"
  } else {
    Write-Host "Connecting to $($match.label) ($user@$ssh_host)..." -ForegroundColor Green
    ssh.exe -p $port "$user@$ssh_host"
  }
}

function ssh {
  $hostsPath = "$HOME\.haru\ssh_hosts.json"
  if (Test-Path $hostsPath) {
    $hosts = Get-Content $hostsPath -Raw | ConvertFrom-Json
    if ($args.Count -eq 1) {
      $query = $args[0].ToLower()
      foreach ($h in $hosts) {
        if ($h.label.ToLower() -eq $query -or $h.label.ToLower().Replace(" ", "-") -eq $query) {
          /ssh $args[0]
          return
        }
      }
    }
  }
  ssh.exe @args
}

$ExecutionContext.InvokeCommand.CommandNotFoundAction = {
  param($Name, $CommandLookupArgs)
  if ($Name -eq '/ssh') {
    $CommandLookupArgs.CommandScriptBlock = {
      /ssh @args
    }
    $CommandLookupArgs.StopSearch = $true
  }
}
