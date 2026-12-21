@echo off
rem Repo shim: type `haru` from the HARU checkout.
rem Prefers a release CLI, falls back to debug, builds once if neither exists.
setlocal
set "ROOT=%~dp0"
set "CLI=%ROOT%target\release\haru-cli.exe"
if not exist "%CLI%" set "CLI=%ROOT%target\debug\haru-cli.exe"
if not exist "%CLI%" (
  pushd "%ROOT%"
  cargo build -p haru-cli --bin haru-cli
  popd
  set "CLI=%ROOT%target\debug\haru-cli.exe"
)
if not exist "%CLI%" (
  echo haru: CLI was not built. Run: cargo build -p haru-cli
  exit /b 1
)
"%CLI%" %*
exit /b %ERRORLEVEL%
