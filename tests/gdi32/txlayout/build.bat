@echo off
rem Build the txlayout fixture of the gdi32 group, tests\gdi32\txlayout,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === txlayout
cd /d "%~dp0"
call ..\..\common\stamp.bat txlayout.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% txlayout.c gdi32.lib
if errorlevel 1 (echo %~nx0: txlayout failed & exit /b 1)
del txlayout.obj
goto :eof

