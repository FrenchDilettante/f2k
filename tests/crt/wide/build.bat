@echo off
rem Build the wide fixture of the crt group, tests\crt\wide,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === wide
cd /d "%~dp0"
call ..\..\common\stamp.bat wide.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wide.c
if errorlevel 1 (echo %~nx0: wide failed & exit /b 1)
del wide.obj
goto :eof

