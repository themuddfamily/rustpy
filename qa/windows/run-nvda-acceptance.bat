@echo off
rem RustPy Windows GUI and NVDA screen-reader acceptance.
rem Double-click this file (keep run-nvda-acceptance.ps1 in the same folder).
rem It runs for about five minutes; do not use the keyboard or mouse meanwhile.
rem At the end it prints the path of a zip file to send back.
rem Options are passed on, for example:  run-nvda-acceptance.bat -SkipNvda
setlocal
rem Started from PowerShell 7, Windows PowerShell would inherit its module path and lose commands.
set "PSModulePath="
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run-nvda-acceptance.ps1" %*
set "RESULT=%ERRORLEVEL%"
echo.
if "%RESULT%"=="0" echo All checks passed.
if "%RESULT%"=="1" echo Some checks failed. Please send the zip file named above.
if "%RESULT%"=="2" echo The run could not be completed. Please send the zip file named above.
if "%RESULT%"=="3" echo NVDA is already running. Quit NVDA and run this again, or add -SkipNvda.
if not defined CI pause
exit /b %RESULT%
