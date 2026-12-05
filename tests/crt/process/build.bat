@echo off
rem Build the process fixture of the crt group, tests\crt\process,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === process
cd /d "%~dp0"
call ..\..\common\stamp.bat process.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% process.c
if errorlevel 1 (echo %~nx0: process failed & exit /b 1)
del process.obj
goto :eof

