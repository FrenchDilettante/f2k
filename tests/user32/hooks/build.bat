@echo off
rem Build the hooks fixture of the user32 group, tests\user32\hooks,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === hooks
cd /d "%~dp0"
call ..\..\common\stamp.bat hooks.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% hooks.c user32.lib
if errorlevel 1 (echo %~nx0: hooks failed & exit /b 1)
del hooks.obj
goto :eof

