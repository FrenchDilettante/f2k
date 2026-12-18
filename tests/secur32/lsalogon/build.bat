@echo off
rem Build the lsalogon fixture of the secur32 group, tests\secur32\lsalogon,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === lsalogon
cd /d "%~dp0"
call ..\..\common\stamp.bat lsalogon.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% lsalogon.c
if errorlevel 1 (echo %~nx0: lsalogon failed & exit /b 1)
del lsalogon.obj
goto :eof
