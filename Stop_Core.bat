@echo off
pushd "%~dp0" || exit /b 1
if exist state echo stop>state\stop
popd