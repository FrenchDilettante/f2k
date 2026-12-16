@echo off
rem Build the userenv fixture of the userenv group, tests\userenv\userenv,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === userenv
cd /d "%~dp0"
call ..\..\common\stamp.bat userenv.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% userenv.c
if errorlevel 1 (echo %~nx0: userenv failed ^& exit /b 1)
del userenv.obj
goto :eof
