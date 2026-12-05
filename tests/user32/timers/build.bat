@echo off
rem Build the timers fixture of the user32 group, tests\user32\timers,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === timers
cd /d "%~dp0"
call ..\..\common\stamp.bat timers.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% timers.c user32.lib
if errorlevel 1 (echo %~nx0: timers failed & exit /b 1)
del timers.obj
goto :eof

