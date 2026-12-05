@echo off
rem Build the scroll fixture of the user32 group, tests\user32\scroll,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === scroll
cd /d "%~dp0"
call ..\..\common\stamp.bat scroll.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% scroll.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: scroll failed & exit /b 1)
del scroll.obj
goto :eof

