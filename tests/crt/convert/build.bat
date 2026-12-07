@echo off
rem Build the convert fixture of the crt group, tests\crt\convert,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === convert
cd /d "%~dp0"
call ..\..\common\stamp.bat convert.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% convert.c
if errorlevel 1 (echo %~nx0: convert failed & exit /b 1)
del convert.obj
goto :eof
