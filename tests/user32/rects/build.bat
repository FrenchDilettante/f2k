@echo off
rem Build the rects fixture of the user32 group, tests\user32\rects,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === rects
cd /d "%~dp0"
call ..\..\common\stamp.bat rects.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% rects.c user32.lib
if errorlevel 1 (echo %~nx0: rects failed & exit /b 1)
del rects.obj
goto :eof

