@echo off
rem Build the ntquery fixture of the kernel32 group, tests\kernel32\ntquery,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === ntquery
cd /d "%~dp0"
call ..\..\common\stamp.bat ntquery.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ntquery.c kernel32.lib advapi32.lib
if errorlevel 1 (echo %~nx0: ntquery failed & exit /b 1)
del ntquery.obj
goto :eof

