function ls {
  param([string]$Path = '.')
  $esc = [char]27; $rst = "$esc[0m"; $dim = "$esc[38;2;80;85;95m"; $bold = "$esc[1m"

  $gitStatus = @{}; $gitRoot = $null
  if ((Get-Command git -ErrorAction SilentlyContinue) -and (git rev-parse --is-inside-work-tree 2>$null)) {
    $gr = git rev-parse --show-toplevel 2>$null
    if ($gr) {
      $gitRoot = $gr.Trim().Replace('/','\')
      git status --porcelain 2>$null | ForEach-Object {
        if ($_ -match '^(.)(.)\s+(.+)$') { $gitStatus[$Matches[3].Trim('"')] = @{ X=$Matches[1]; Y=$Matches[2] } }
      }
    }
  }

  $items = Get-ChildItem -Path $Path -Force:$false 2>$null
  if (-not $items) { Write-Host "  ${dim}(empty)$rst"; return }

  $dirs  = @($items | Where-Object { $_.PSIsContainer }  | Sort-Object Name)
  $files = @($items | Where-Object { -not $_.PSIsContainer } | Sort-Object Name)
  $all   = $dirs + $files

  $nameW = [math]::Max(24, ($all | ForEach-Object { $_.Name.Length } | Measure-Object -Maximum).Maximum)

  Write-Host ""
  foreach ($item in $all) {
    $name = $item.Name
    $ext  = [System.IO.Path]::GetExtension($name).ToLower()
    $icon = Get-NoriIcon -Name $name -IsDir $item.PSIsContainer -Ext $ext
    $c    = $icon.C

    if ($item.PSIsContainer) {
      $childCount = try { (Get-ChildItem $item.FullName -ErrorAction Stop | Measure-Object).Count } catch { 0 }
      $sizeStr = "${dim}${childCount} items$rst"
      $displayName = "${c}${bold}${name}/$rst"
    } else {
      $bytes = $item.Length
      $sizeStr = if ($bytes -lt 1024) { "${dim}${bytes} B$rst" }
        elseif ($bytes -lt 1048576)   { "${dim}$([math]::Round($bytes/1024,1)) KB$rst" }
        elseif ($bytes -lt 1073741824){ "${dim}$([math]::Round($bytes/1048576,1)) MB$rst" }
        else                          { "${dim}$([math]::Round($bytes/1073741824,1)) GB$rst" }
      $displayName = "${c}${name}$rst"
    }

    $date = $item.LastWriteTime.ToString('dd MMM  HH:mm')

    $gitBadge = ''
    if ($gitRoot) {
      $fullName = $item.FullName
      $rel = ''
      if ($fullName -like "$gitRoot*") {
        $rel = $fullName.Substring($gitRoot.Length).TrimStart('\').Replace('\','/')
      }
      if ($rel -and $gitStatus.ContainsKey($rel)) {
        $s = $gitStatus[$rel]
        if ($s.X -ne ' ' -and $s.X -ne '?') { $gitBadge = "  $esc[38;2;0;255;157m$([char]0xf00c)$rst" }
        elseif ($s.Y -eq '?')               { $gitBadge = "  $esc[38;2;255;65;54m$([char]0xf128)$rst"  }
        elseif ($s.Y -ne ' ')               { $gitBadge = "  $esc[38;2;255;133;27m$([char]0xf040)$rst" }
      }
    }

    # ── layout: icon  name  (padded)  size  date  git ───────────────────
    $pad = ' ' * [math]::Max(0, $nameW - $name.Length + 2)
    $dateStr = "$dim$date$rst"
    Write-Host ("  " + $icon.G + "  " + $displayName + $pad + $sizeStr + "  " + $dateStr + $gitBadge)
  }
}
