@echo off
setlocal
cd /d "%~dp0"
if not exist "dist\TSMP3.exe" (
    call build_windows.cmd || exit /b 1
)
start "" "dist\TSMP3.exe"
