@echo off
rem Build the msvcrt fixture of the crt group, tests\crt\msvcrt,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === msvcrt
cd /d "%~dp0"
call ..\..\common\stamp.bat msvcrt.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% msvcrt.c
if errorlevel 1 (echo %~nx0: msvcrt failed & exit /b 1)
del msvcrt.obj
goto :eof

