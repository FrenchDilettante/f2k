@echo off
rem Build the guidc fixture of the gdi32 group, tests\gdi32\guidc,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === guidc
cd /d "%~dp0"
call ..\..\common\stamp.bat guidc.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guidc.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: guidc failed & exit /b 1)
del guidc.obj
goto :eof

