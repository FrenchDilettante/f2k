@echo off
rem Build the lcid fixture of the kernel32 group, tests\kernel32\lcid,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === lcid
cd /d "%~dp0"
call ..\..\common\stamp.bat lcid.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% lcid.c kernel32.lib
if errorlevel 1 (echo %~nx0: lcid failed & exit /b 1)
del lcid.obj
goto :eof
