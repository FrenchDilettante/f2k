@echo off
rem Build the math fixture of the crt group, tests\crt\math,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === math
cd /d "%~dp0"
call ..\..\common\stamp.bat math.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% math.c
if errorlevel 1 (echo %~nx0: math failed & exit /b 1)
del math.obj
goto :eof
