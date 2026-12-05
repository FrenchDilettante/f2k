@echo off
rem Build the exit0 fixture of the core group, tests\core\exit0,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === exit0
cd /d "%~dp0"
cl /nologo exit0.c /link /NODEFAULTLIB /ENTRY:ExitMain /SUBSYSTEM:CONSOLE kernel32.lib
if errorlevel 1 (echo %~nx0: exit0 failed & exit /b 1)
del exit0.obj
goto :eof

