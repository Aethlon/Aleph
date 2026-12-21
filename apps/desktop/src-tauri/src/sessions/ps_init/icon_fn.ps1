function Get-NoriIcon {
  param([string]$Name, [bool]$IsDir, [string]$Ext)
  $e = [char]27
  if ($IsDir) {
    return @{ G = "$e[38;2;0;191;255m$([char]0xf07b)$e[0m"; C = "$e[38;2;0;191;255m" }
  }
  $n = $Name.ToLower()
  if ($n -eq 'dockerfile' -or $n -like 'dockerfile.*') { return @{ G = "$e[38;2;0;135;255m$([char]0xf308)$e[0m"; C = "$e[38;2;0;135;255m" } }
  if ($n -eq 'makefile' -or $n -eq 'cargo.toml' -or $n -eq 'cargo.lock') { return @{ G = "$e[38;2;244;79;37m$([char]0xe7a8)$e[0m"; C = "$e[38;2;244;79;37m" } }
  if ($n -eq 'package.json' -or $n -eq 'package-lock.json') { return @{ G = "$e[38;2;241;224;90m$([char]0xe74e)$e[0m"; C = "$e[38;2;241;224;90m" } }
  if ($n -eq 'tsconfig.json') { return @{ G = "$e[38;2;49;120;198m$([char]0xe628)$e[0m"; C = "$e[38;2;49;120;198m" } }
  if ($n -like '.git*') { return @{ G = "$e[38;2;240;80;50m$([char]0xe702)$e[0m"; C = "$e[38;2;240;80;50m" } }
  if ($n -like '.env*') { return @{ G = "$e[38;2;236;178;66m$([char]0xf462)$e[0m"; C = "$e[38;2;236;178;66m" } }
  switch ($Ext) {
    '.rs'    { return @{ G = "$e[38;2;244;79;37m$([char]0xe7a8)$e[0m";   C = "$e[38;2;244;79;37m"   } }
    '.ts'    { return @{ G = "$e[38;2;49;120;198m$([char]0xe628)$e[0m";  C = "$e[38;2;49;120;198m"  } }
    '.tsx'   { return @{ G = "$e[38;2;0;188;212m$([char]0xe7ba)$e[0m";   C = "$e[38;2;0;188;212m"   } }
    '.js'    { return @{ G = "$e[38;2;241;224;90m$([char]0xe74e)$e[0m";  C = "$e[38;2;241;224;90m"  } }
    '.jsx'   { return @{ G = "$e[38;2;97;218;251m$([char]0xe7ba)$e[0m";  C = "$e[38;2;97;218;251m"  } }
    '.json'  { return @{ G = "$e[38;2;250;200;20m$([char]0xe60b)$e[0m";  C = "$e[38;2;250;200;20m"  } }
    '.toml'  { return @{ G = "$e[38;2;158;163;176m$([char]0xe7a8)$e[0m"; C = "$e[38;2;158;163;176m" } }
    '.yaml'  { return @{ G = "$e[38;2;204;102;51m$([char]0xe674)$e[0m";  C = "$e[38;2;204;102;51m"  } }
    '.yml'   { return @{ G = "$e[38;2;204;102;51m$([char]0xe674)$e[0m";  C = "$e[38;2;204;102;51m"  } }
    '.md'    { return @{ G = "$e[38;2;8;151;223m$([char]0xf48a)$e[0m";   C = "$e[38;2;8;151;223m"   } }
    '.html'  { return @{ G = "$e[38;2;227;76;38m$([char]0xe736)$e[0m";   C = "$e[38;2;227;76;38m"   } }
    '.css'   { return @{ G = "$e[38;2;86;61;200m$([char]0xe749)$e[0m";   C = "$e[38;2;86;61;200m"   } }
    '.scss'  { return @{ G = "$e[38;2;204;102;153m$([char]0xe74b)$e[0m"; C = "$e[38;2;204;102;153m" } }
    '.py'    { return @{ G = "$e[38;2;255;212;59m$([char]0xe73c)$e[0m";   C = "$e[38;2;255;212;59m"  } }
    '.sh'    { return @{ G = "$e[38;2;85;201;83m$([char]0xf489)$e[0m";   C = "$e[38;2;85;201;83m"   } }
    '.ps1'   { return @{ G = "$e[38;2;81;160;212m$([char]0xe680)$e[0m";  C = "$e[38;2;81;160;212m"  } }
    '.png'   { return @{ G = "$e[38;2;140;190;120m$([char]0xf1c5)$e[0m"; C = "$e[38;2;140;190;120m" } }
    '.jpg'   { return @{ G = "$e[38;2;140;190;120m$([char]0xf1c5)$e[0m"; C = "$e[38;2;140;190;120m" } }
    '.jpeg'  { return @{ G = "$e[38;2;140;190;120m$([char]0xf1c5)$e[0m"; C = "$e[38;2;140;190;120m" } }
    '.svg'   { return @{ G = "$e[38;2;255;166;0m$([char]0xf1c5)$e[0m";   C = "$e[38;2;255;166;0m"   } }
    '.mp4'   { return @{ G = "$e[38;2;180;100;220m$([char]0xf1c8)$e[0m"; C = "$e[38;2;180;100;220m" } }
    '.zip'   { return @{ G = "$e[38;2;200;120;40m$([char]0xf1c6)$e[0m";  C = "$e[38;2;200;120;40m"  } }
    '.tar'   { return @{ G = "$e[38;2;200;120;40m$([char]0xf1c6)$e[0m";  C = "$e[38;2;200;120;40m"  } }
    '.gz'    { return @{ G = "$e[38;2;200;120;40m$([char]0xf1c6)$e[0m";  C = "$e[38;2;200;120;40m"  } }
    '.exe'   { return @{ G = "$e[38;2;80;200;80m$([char]0xf17a)$e[0m";   C = "$e[38;2;80;200;80m"   } }
    '.txt'   { return @{ G = "$e[38;2;150;150;150m$([char]0xf15c)$e[0m"; C = "$e[38;2;150;150;150m" } }
    '.pdf'   { return @{ G = "$e[38;2;220;50;50m$([char]0xf1c1)$e[0m";   C = "$e[38;2;220;50;50m"   } }
    '.lock'  { return @{ G = "$e[38;2;200;200;60m$([char]0xf023)$e[0m";  C = "$e[38;2;200;200;60m"  } }
    '.sql'   { return @{ G = "$e[38;2;0;150;255m$([char]0xf1c0)$e[0m";   C = "$e[38;2;0;150;255m"   } }
    '.go'    { return @{ G = "$e[38;2;0;173;216m$([char]0xe627)$e[0m";   C = "$e[38;2;0;173;216m"   } }
    '.cs'    { return @{ G = "$e[38;2;104;33;122m$([char]0xe61b)$e[0m";  C = "$e[38;2;104;33;122m"  } }
    default  { return @{ G = "$e[38;2;110;115;125m$([char]0xf15b)$e[0m"; C = "$e[38;2;110;115;125m" } }
  }
}
