@echo off
rem Build the winmisc fixture of the user32 group, tests\user32\winmisc,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === winmisc
cd /d "%~dp0"
call ..\..\common\stamp.bat winmisc.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% winmisc.c user32.lib
if errorlevel 1 (echo %~nx0: winmisc failed & exit /b 1)
del winmisc.obj
goto :eof

