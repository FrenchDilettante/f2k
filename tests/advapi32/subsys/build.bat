@echo off
rem Build the subsys fixture of the advapi32 group, tests\advapi32\subsys,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === subsys
cd /d "%~dp0"
call ..\..\common\stamp.bat subsys.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% subsys.c advapi32.lib
if errorlevel 1 (echo %~nx0: subsys failed & exit /b 1)
del subsys.obj
goto :eof
