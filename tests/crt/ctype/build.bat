@echo off
rem Build the ctype fixture of the crt group, tests\crt\ctype,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === ctype
cd /d "%~dp0"
call ..\..\common\stamp.bat ctype.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ctype.c
if errorlevel 1 (echo %~nx0: ctype failed & exit /b 1)
del ctype.obj
goto :eof
