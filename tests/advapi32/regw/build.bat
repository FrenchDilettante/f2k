@echo off
rem Build the regw fixture of the advapi32 group, tests\advapi32\regw,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === regw
cd /d "%~dp0"
call ..\..\common\stamp.bat regw.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% regw.c advapi32.lib
if errorlevel 1 (echo %~nx0: regw failed & exit /b 1)
del regw.obj
goto :eof
