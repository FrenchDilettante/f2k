@echo off
rem Build the dcstate fixture of the gdi32 group, tests\gdi32\dcstate,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === dcstate
cd /d "%~dp0"
call ..\..\common\stamp.bat dcstate.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dcstate.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: dcstate failed & exit /b 1)
del dcstate.obj
goto :eof

