try { Import-Module PSReadLine -ErrorAction SilentlyContinue } catch {}
if (Get-Module PSReadLine -ErrorAction SilentlyContinue) {
  # Query the already-imported module in memory — avoids the slow -ListAvailable
  # filesystem scan that walks every directory in $env:PSModulePath on startup.
  $psrl = Get-Module PSReadLine | Sort-Object Version -Descending | Select-Object -First 1
  $psrlVer = $psrl.Version
  Set-PSReadLineKeyHandler -Chord 'Ctrl+LeftArrow'  -Function BackwardWord;
  Set-PSReadLineKeyHandler -Chord 'Ctrl+RightArrow' -Function ForwardWord;
  Set-PSReadLineKeyHandler -Chord 'Ctrl+Backspace'  -Function BackwardDeleteWord;
  Set-PSReadLineKeyHandler -Chord 'Ctrl+Delete'     -Function DeleteWord;

  # Basic options available broadly
  try { Set-PSReadLineOption -EditMode Windows } catch {}
  try { Set-PSReadLineOption -HistoryNoDuplicates:$true } catch {}
  try { Set-PSReadLineOption -HistorySearchCursorMovesToEnd:$true } catch {}

  # Features that require newer PSReadLine versions (2.1+ / 2.2+)
  if ($psrlVer -ge [version]'2.1') {
    try { Set-PSReadLineOption -PredictionSource HistoryAndPlugin } catch {
      try { Set-PSReadLineOption -PredictionSource History } catch {}
    }
  }
  if ($psrlVer -ge [version]'2.2') {
    try { Set-PSReadLineOption -PredictionViewStyle InlineView } catch {}
    try { Set-PSReadLineOption -Colors @{ InlinePrediction = "$([char]27)[38;2;145;145;158m" } } catch {}
    try { Set-PSReadLineKeyHandler -Chord 'RightArrow' -Function ForwardChar } catch {}
    try { Set-PSReadLineKeyHandler -Chord 'Ctrl+f' -Function AcceptSuggestion } catch {}
  } else {
    # Fallback for older versions
    try { Set-PSReadLineKeyHandler -Chord 'RightArrow' -Function ForwardChar } catch {}
  }

  # Menu completion and history search are widely supported
  try { Set-PSReadLineKeyHandler -Chord 'Tab' -Function MenuComplete } catch {}
  try { Set-PSReadLineKeyHandler -Chord 'UpArrow' -Function HistorySearchBackward } catch {}
  try { Set-PSReadLineKeyHandler -Chord 'DownArrow' -Function HistorySearchForward } catch {}
}
