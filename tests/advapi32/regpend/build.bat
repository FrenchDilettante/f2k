@echo off
rem Build the regpend fixture of the advapi32 group, tests\advapi32\regpend,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === regpend
cd /d "%~dp0"
call ..\..\common\stamp.bat regpend.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% regpend.c advapi32.lib
if errorlevel 1 (echo %~nx0: regpend failed & exit /b 1)
del regpend.obj
goto :eof
