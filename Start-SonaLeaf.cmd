@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "app=%~dp0LocalBuild\SonaLeaf"
if not exist "%app%\SonaLeaf.exe" (
  echo SonaLeaf.exe is missing. Please extract the Windows package first.
  if /i not "%~1"=="--check" pause
  exit /b 1
)
if /i "%~1"=="--check" (
  echo "%app%\SonaLeaf.exe"
  exit /b 0
)
start "" /d "%app%" "%app%\SonaLeaf.exe"
exit /b %errorlevel%
