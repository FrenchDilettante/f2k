@echo off
rem Build the ret0 fixture of the core group, tests\core\ret0,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === ret0
cd /d "%~dp0"
cl /nologo ret0.c
if errorlevel 1 (echo %~nx0: ret0 failed & exit /b 1)
del ret0.obj
goto :eof

