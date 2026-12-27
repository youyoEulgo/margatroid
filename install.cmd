@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "NoDefaultCurrentDirectoryInExePath=1"
where.exe bun.exe >nul 2>&1 || (
    echo Install Bun first: https://bun.sh/ 1>&2
    exit /b 1
)
bun.exe --no-install "%~dp0install.ts" %*
exit /b %errorlevel%
