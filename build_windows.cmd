@echo off
setlocal
cd /d "%~dp0"
cargo build --release --locked || exit /b 1
if not exist dist mkdir dist
copy /y "target\release\tsmp3.exe" "dist\TSMP3.exe" >nul || exit /b 1
powershell -NoProfile -Command "$ErrorActionPreference='Stop'; $sha=[Security.Cryptography.SHA256]::Create(); $hash=$sha.ComputeHash([IO.File]::ReadAllBytes('dist\TSMP3.exe')); [IO.File]::WriteAllText('dist\SHA256SUMS.txt', [BitConverter]::ToString($hash).Replace('-','').ToLowerInvariant() + '  TSMP3.exe' + [Environment]::NewLine)"
if errorlevel 1 exit /b 1
echo %CD%\dist\TSMP3.exe
