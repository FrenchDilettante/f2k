@echo off
rem Build the lowio fixture of the crt group, tests\crt\lowio,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === lowio
cd /d "%~dp0"
call ..\..\common\stamp.bat lowio.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% lowio.c
if errorlevel 1 (echo %~nx0: lowio failed & exit /b 1)
del lowio.obj
goto :eof
