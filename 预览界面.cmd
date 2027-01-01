@echo off
setlocal
if not defined DIVECRATE_PREVIEW_NODE (
    node --version >nul 2>&1
    if errorlevel 1 if exist "%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\node\bin\node.exe" (
        set "DIVECRATE_PREVIEW_NODE=%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\node\bin\node.exe"
    )
)
if not defined DIVECRATE_PREVIEW_NODE set "DIVECRATE_PREVIEW_NODE=node"
"%DIVECRATE_PREVIEW_NODE%" "%~dp0tools\ui-preview\preview.mjs" %*
if not errorlevel 1 exit /b 0
echo Preview failed. Check the .NET SDK, Node.js and the messages above.
pause
exit /b 1
