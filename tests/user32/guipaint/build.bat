@echo off
rem Build the guipaint fixture of the user32 group, tests\user32\guipaint,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === guipaint
cd /d "%~dp0"
call ..\..\common\stamp.bat guipaint.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guipaint.c user32.lib
if errorlevel 1 (echo %~nx0: guipaint failed & exit /b 1)
del guipaint.obj
goto :eof

