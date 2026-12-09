@echo off
setlocal
if defined ONTO_BIN (
  "%ONTO_BIN%" mcp
  exit /b %ERRORLEVEL%
)
if exist "%USERPROFILE%\.onto\bin\onto.exe" (
  "%USERPROFILE%\.onto\bin\onto.exe" mcp
  exit /b %ERRORLEVEL%
)
if exist "%~dp0..\..\..\..\target\release\onto.exe" (
  "%~dp0..\..\..\..\target\release\onto.exe" mcp
  exit /b %ERRORLEVEL%
)
onto mcp
