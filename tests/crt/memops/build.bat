@echo off
rem Build the memops fixture of the crt group, tests\crt\memops,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === memops
cd /d "%~dp0"
call ..\..\common\stamp.bat memops.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% memops.c
if errorlevel 1 (echo %~nx0: memops failed & exit /b 1)
del memops.obj
goto :eof
