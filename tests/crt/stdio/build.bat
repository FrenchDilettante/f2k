@echo off
rem Build the stdio fixture of the crt group, tests\crt\stdio,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === stdio
cd /d "%~dp0"
call ..\..\common\stamp.bat stdio.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% stdio.c
if errorlevel 1 (echo %~nx0: stdio failed & exit /b 1)
del stdio.obj
goto :eof
