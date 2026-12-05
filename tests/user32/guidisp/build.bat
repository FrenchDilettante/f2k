@echo off
rem Build the guidisp fixture of the user32 group, tests\user32\guidisp,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === guidisp
cd /d "%~dp0"
call ..\..\common\stamp.bat guidisp.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guidisp.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: guidisp failed & exit /b 1)
del guidisp.obj
goto :eof

