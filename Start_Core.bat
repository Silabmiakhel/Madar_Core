@echo off
setlocal
pushd "%~dp0" || exit /b 1
title MADAR Core
"venv\Scripts\python.exe" start_core.py
if errorlevel 1 pause
popd