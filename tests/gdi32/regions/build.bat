@echo off
rem Build the regions fixture of the gdi32 group, tests\gdi32\regions,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === regions
cd /d "%~dp0"
call ..\..\common\stamp.bat regions.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% regions.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: regions failed & exit /b 1)
del regions.obj
goto :eof

