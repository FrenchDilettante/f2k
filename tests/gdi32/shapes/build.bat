@echo off
rem Build the shapes fixture of the gdi32 group, tests\gdi32\shapes,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === shapes
cd /d "%~dp0"
call ..\..\common\stamp.bat shapes.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% shapes.c gdi32.lib
if errorlevel 1 (echo %~nx0: shapes failed & exit /b 1)
del shapes.obj
goto :eof

