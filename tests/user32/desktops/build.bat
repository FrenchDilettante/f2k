@echo off
rem Build the desktops fixture of the user32 group, tests\user32\desktops,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === desktops
cd /d "%~dp0"
call ..\..\common\stamp.bat desktops.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% desktops.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: desktops failed & exit /b 1)
del desktops.obj
goto :eof

