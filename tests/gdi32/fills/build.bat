@echo off
rem Build the fills fixture of the gdi32 group, tests\gdi32\fills,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === fills
cd /d "%~dp0"
call ..\..\common\stamp.bat fills.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% fills.c gdi32.lib
if errorlevel 1 (echo %~nx0: fills failed & exit /b 1)
del fills.obj
goto :eof

