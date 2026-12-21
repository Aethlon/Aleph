function prompt {
  $loc = $executionContext.SessionState.Path.CurrentLocation.ToString();
  $esc = [char]27;
  $bel = [char]7;
  $jade = "$esc[38;2;0;255;157m";
  $dim  = "$esc[38;2;100;105;115m";
  $rst  = "$esc[0m";

  # ── Git info (fast path) ──────────────────────────────────────────────────
  # Cache git command existence once per session to avoid repeated PATH scans.
  if ($null -eq $global:NoriGitAvailable) {
    $global:NoriGitAvailable = [bool](Get-Command git -CommandType Application -ErrorAction SilentlyContinue)
  }

  $branch = ''
  if ($global:NoriGitAvailable) {
    # Fast .NET walk: find a .git dir/file in current or any parent directory
    # without spawning any subprocess. Avoids calling git rev-parse.
    $gitRoot = $null
    $dir = [System.IO.DirectoryInfo]$loc
    while ($dir) {
      $candidate = [System.IO.Path]::Combine($dir.FullName, '.git')
      if ([System.IO.Directory]::Exists($candidate) -or [System.IO.File]::Exists($candidate)) {
        $gitRoot = $dir.FullName
        break
      }
      $dir = $dir.Parent
    }

    if ($gitRoot) {
      # Single git call: --branch includes ahead/behind; -uno skips untracked scan;
      # --porcelain=v1 gives a machine-parseable header line.
      $status = git status --branch --porcelain=v1 -uno 2>$null
      if ($status) {
        # Header line: ## <branch>...origin/<branch> [ahead N, behind M]
        $header = ($status | Select-Object -First 1) -replace '^## ',''
        # Extract branch name (before '...' or end of string)
        $b = ($header -split '\.{3}|\s')[0]
        $aheadBehind = ''
        if ($header -match 'ahead (\d+)')  { $aheadBehind += " $jade$([char]0xf062) $($Matches[1])$rst" }
        if ($header -match 'behind (\d+)') { $aheadBehind += " $esc[38;2;255;133;27m$([char]0xf063) $($Matches[1])$rst" }
        if ($b -and $b -ne 'HEAD') { $branch = "  $jade$([char]0xf418) $b$rst$aheadBehind" }
      }
    }
  }

  # ── Shell integration markers ─────────────────────────────────────────────
  if ($global:NoriPromptSeen) {
    $exitCode = if ($?) { 0 } elseif ($LASTEXITCODE -ne $null) { [int]$LASTEXITCODE } else { 1 };
    Write-Host "$esc]133;D;$exitCode$bel" -NoNewline;
  } else {
    $global:NoriPromptSeen = $true;
  }

  # Emit OSC 7 so the terminal host knows our CWD
  $osc7 = "$esc]7;file://$($env:COMPUTERNAME)/$($loc.Replace('\\','/'))$bel";
  Write-Host $osc7 -NoNewline;

  # Make the path text an OSC 8 clickable link
  $loc_url = $loc.Replace('\','/');
  $osc8_start = "$esc]8;;file://$($env:COMPUTERNAME)/$loc_url$bel";
  $osc8_end = "$esc]8;;$bel";

  Write-Host ("$jade$([char]0xf120) haru$rst  $dim$osc8_start$loc$osc8_end$rst$branch") -NoNewline;
  return " $jade$([char]0x276f)$rst "
}
