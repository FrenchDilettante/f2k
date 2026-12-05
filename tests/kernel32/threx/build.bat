@echo off
rem Build the threx fixture of the kernel32 group, tests\kernel32\threx,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === threx
cd /d "%~dp0"
call ..\..\common\stamp.bat threx.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% threx.c kernel32.lib
if errorlevel 1 (echo %~nx0: threx failed & exit /b 1)
del threx.obj
goto :eof
