@echo off
rem Build the filesec fixture of the advapi32 group, tests\advapi32\filesec,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === filesec
cd /d "%~dp0"
call ..\..\common\stamp.bat filesec.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% filesec.c advapi32.lib
if errorlevel 1 (echo %~nx0: filesec failed & exit /b 1)
del filesec.obj
goto :eof

