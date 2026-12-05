@echo off
rem Build the bitmaps2 fixture of the gdi32 group, tests\gdi32\bitmaps2,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === bitmaps2
cd /d "%~dp0"
call ..\..\common\stamp.bat bitmaps2.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% bitmaps2.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: bitmaps2 failed & exit /b 1)
del bitmaps2.obj
goto :eof

