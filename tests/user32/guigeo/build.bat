@echo off
rem Build the guigeo fixture of the user32 group, tests\user32\guigeo,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === guigeo
cd /d "%~dp0"
call ..\..\common\stamp.bat guigeo.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guigeo.c user32.lib
if errorlevel 1 (echo %~nx0: guigeo failed & exit /b 1)
del guigeo.obj
goto :eof

