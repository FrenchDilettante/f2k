@echo off
rem Build the guimsg fixture of the user32 group, tests\user32\guimsg,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === guimsg
cd /d "%~dp0"
call ..\..\common\stamp.bat guimsg.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guimsg.c user32.lib
if errorlevel 1 (echo %~nx0: guimsg failed & exit /b 1)
del guimsg.obj
goto :eof

