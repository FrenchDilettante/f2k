@echo off
rem Build the bare fixture of the core group, tests\core\bare,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === bare
cd /d "%~dp0"
cl /nologo bare.c /link /NODEFAULTLIB /ENTRY:BareMain /SUBSYSTEM:CONSOLE kernel32.lib
if errorlevel 1 (echo %~nx0: bare failed & exit /b 1)
del bare.obj
goto :eof

