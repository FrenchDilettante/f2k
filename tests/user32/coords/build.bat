@echo off
rem Build the coords fixture of the user32 group, tests\user32\coords,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === coords
cd /d "%~dp0"
call ..\..\common\stamp.bat coords.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% coords.c user32.lib
if errorlevel 1 (echo %~nx0: coords failed & exit /b 1)
del coords.obj
goto :eof

