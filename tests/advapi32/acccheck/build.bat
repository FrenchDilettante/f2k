@echo off
rem Build the acccheck fixture of the advapi32 group, tests\advapi32\acccheck,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === acccheck
cd /d "%~dp0"
call ..\..\common\stamp.bat acccheck.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% acccheck.c advapi32.lib
if errorlevel 1 (echo %~nx0: acccheck failed & exit /b 1)
del acccheck.obj
goto :eof

