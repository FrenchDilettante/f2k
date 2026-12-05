@echo off
rem Build the strings fixture of the crt group, tests\crt\strings,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === strings
cd /d "%~dp0"
call ..\..\common\stamp.bat strings.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% strings.c
if errorlevel 1 (echo %~nx0: strings failed & exit /b 1)
del strings.obj
goto :eof

