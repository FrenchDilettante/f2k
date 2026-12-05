@echo off
rem Build the winsta fixture of the user32 group, tests\user32\winsta,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === winsta
cd /d "%~dp0"
call ..\..\common\stamp.bat winsta.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% winsta.c user32.lib
if errorlevel 1 (echo %~nx0: winsta failed & exit /b 1)
del winsta.obj
goto :eof

