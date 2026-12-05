@echo off
rem Build the mapmode fixture of the gdi32 group, tests\gdi32\mapmode,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === mapmode
cd /d "%~dp0"
call ..\..\common\stamp.bat mapmode.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% mapmode.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: mapmode failed & exit /b 1)
del mapmode.obj
goto :eof

