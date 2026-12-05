@echo off
rem Build the hello fixture of the core group, tests\core\hello,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === hello
cd /d "%~dp0"
cl /nologo hello.c
if errorlevel 1 (echo %~nx0: hello failed & exit /b 1)
del hello.obj
goto :eof

