@echo off
setlocal
cd /d "%~dp0"
rem Windows marks files that came from the internet; take the mark off this folder.
powershell -NoProfile -Command "Get-ChildItem -Recurse -File -LiteralPath . | Unblock-File"

where cargo >nul 2>nul
if errorlevel 1 (
  echo cargo was not found. Install Rust from https://rustup.rs/
  goto failed
)

cargo build --release --locked
if errorlevel 1 goto failed

if not exist dist mkdir dist
rem A running copy cannot be replaced: ask it to quit first.
if exist dist\snapfade.exe start /wait "" dist\snapfade.exe --quit
copy /y target\release\snapfade.exe dist\snapfade.exe >nul
if errorlevel 1 goto failed

echo.
echo Done: %CD%\dist\snapfade.exe
pause
exit /b 0

:failed
echo.
echo Build failed.
pause
exit /b 1
