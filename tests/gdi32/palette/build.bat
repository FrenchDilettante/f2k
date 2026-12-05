@echo off
rem Build the palette fixture of the gdi32 group, tests\gdi32\palette,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === palette
cd /d "%~dp0"
call ..\..\common\stamp.bat palette.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% palette.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: palette failed & exit /b 1)
del palette.obj
goto :eof

