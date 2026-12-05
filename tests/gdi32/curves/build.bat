@echo off
rem Build the curves fixture of the gdi32 group, tests\gdi32\curves,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === curves
cd /d "%~dp0"
call ..\..\common\stamp.bat curves.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% curves.c gdi32.lib
if errorlevel 1 (echo %~nx0: curves failed & exit /b 1)
del curves.obj
goto :eof

