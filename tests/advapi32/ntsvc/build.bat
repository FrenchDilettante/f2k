@echo off
rem Build the ntsvc fixture of the advapi32 group, tests\advapi32\ntsvc,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === ntsvc
cd /d "%~dp0"
call ..\..\common\stamp.bat ntsvc.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ntsvc.c advapi32.lib
if errorlevel 1 (echo %~nx0: ntsvc failed & exit /b 1)
del ntsvc.obj
goto :eof

