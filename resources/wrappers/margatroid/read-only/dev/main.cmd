@echo off
setlocal EnableExtensions DisableDelayedExpansion
if not "%~2"=="--margatroid-tool-worker" exit /b 2
if not defined MARGATROID_HOME exit /b 2
if not defined MARGATROID_TASK_TEMP exit /b 2
set "worker=%~1"
set "appHome=%MARGATROID_HOME%"
set "work=%CD%"
set "template=%~dp0policy.windows.json"
set "policy=%MARGATROID_TASK_TEMP%\mxc.json"
set "mxc=%MARGATROID_HOME%\bin\wxc-exec.exe"
setlocal EnableDelayedExpansion
if not exist "!mxc!" exit /b 1
if not exist "!template!" exit /b 1
rem Encode the request as UTF-8. Expand paths only once, after CMD parsing.
set "page="
set "PATH=!SystemRoot!\System32;!PATH!"
set "NoDefaultCurrentDirectoryInExePath=1"
for /f "tokens=2 delims=:" %%P in ('chcp') do set /a "page=%%P" >nul
if not defined page exit /b 1
chcp 65001 >nul || exit /b 1
set "work=!work:\=/!"
set "appHome=!appHome:\=/!"
set "image=!worker:\=/!"
set "win=!SystemRoot:\=/!"
set "programs=!ProgramFiles:\=/!"
set "userDir=!USERPROFILE:\=/!"
>"!policy!" (for /f "usebackq delims=" %%L in ("!template!") do echo(%%L)
set "rc=!errorlevel!"
chcp !page! >nul || exit /b 1
if not "!rc!"=="0" exit /b 1
"!mxc!" "!policy!" -- "!worker!" --margatroid-tool-worker
exit /b !errorlevel!
