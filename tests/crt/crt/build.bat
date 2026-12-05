@echo off
rem Build the crt fixture of the crt group, tests\crt\crt,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === crt
cd /d "%~dp0"
call ..\..\common\stamp.bat crt.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% crt.c
if errorlevel 1 (echo %~nx0: crt failed & exit /b 1)
del crt.obj
goto :eof

