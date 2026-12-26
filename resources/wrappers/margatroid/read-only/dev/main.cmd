@echo off
setlocal EnableExtensions DisableDelayedExpansion
if not "%~2"=="--margatroid-tool-worker" exit /b 2
if not defined MARGATROID_HOME exit /b 2
if not defined MARGATROID_TASK_TEMP exit /b 2
set "worker=%~1"
set "bin=%MARGATROID_HOME%\bin"
set "tools=%MARGATROID_HOME%\tools"
set "policy=%MARGATROID_TASK_TEMP%\windows-policy.json"
set "base=%~dp0policy.windows.json"
setlocal EnableDelayedExpansion
if not exist "!bin!\landstrip.exe" exit /b 1
"!bin!\landstrip.exe" --version >"!MARGATROID_TASK_TEMP!\version.txt" || exit /b 1
set /p "version=" <"!MARGATROID_TASK_TEMP!\version.txt"
if not "!version!"=="landstrip 0.22.5" exit /b 1
rem Dynamic paths only. Keep all policy switches in the adjacent resource.
>"!policy!" echo {"filesystem":{"allowRead":["!worker:\=/!","!bin:\=/!","!tools:\=/!"]}}
if errorlevel 1 exit /b 1
set "PATH=!bin!;!PATH!"
"!bin!\landstrip.exe" run -p "!base!" -p "!policy!" -- "!worker!" --margatroid-tool-worker
exit /b !errorlevel!
