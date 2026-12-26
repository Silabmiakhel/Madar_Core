@echo off
setlocal
pushd "%~dp0" || exit /b 1
if not exist state mkdir state
>state\stop echo stop
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0stop_core.ps1"
set "RESULT=%ERRORLEVEL%"
popd
exit /b %RESULT%
