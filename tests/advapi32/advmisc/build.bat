@echo off
rem Build the advmisc fixture of the advapi32 group, tests\advapi32\advmisc,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === advmisc
cd /d "%~dp0"
call ..\..\common\stamp.bat advmisc.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% advmisc.c advapi32.lib
if errorlevel 1 (echo %~nx0: advmisc failed & exit /b 1)
del advmisc.obj
goto :eof
