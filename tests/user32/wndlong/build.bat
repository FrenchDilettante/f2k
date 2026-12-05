@echo off
rem Build the wndlong fixture of the user32 group, tests\user32\wndlong,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === wndlong
cd /d "%~dp0"
call ..\..\common\stamp.bat wndlong.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wndlong.c user32.lib
if errorlevel 1 (echo %~nx0: wndlong failed & exit /b 1)
del wndlong.obj
goto :eof

