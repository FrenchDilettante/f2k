@echo off
rem Build the topmost fixture of the user32 group, tests\user32\topmost,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === topmost
cd /d "%~dp0"
call ..\..\common\stamp.bat topmost.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% topmost.c user32.lib
if errorlevel 1 (echo %~nx0: topmost failed & exit /b 1)
del topmost.obj
goto :eof
