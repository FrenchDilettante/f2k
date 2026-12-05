@echo off
rem Build the editctl fixture of the user32 group, tests\user32\editctl,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === editctl
cd /d "%~dp0"
call ..\..\common\stamp.bat editctl.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% editctl.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: editctl failed & exit /b 1)
del editctl.obj
goto :eof

