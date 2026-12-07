@echo off
rem Build the strutil fixture of the crt group, tests\crt\strutil,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === strutil
cd /d "%~dp0"
call ..\..\common\stamp.bat strutil.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% strutil.c
if errorlevel 1 (echo %~nx0: strutil failed & exit /b 1)
del strutil.obj
goto :eof
