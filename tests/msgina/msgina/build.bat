@echo off
rem Build the msgina fixture of the msgina group, tests\msgina\msgina,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === msgina
cd /d "%~dp0"
call ..\..\common\stamp.bat msgina.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% msgina.c user32.lib
if errorlevel 1 (echo %~nx0: msgina failed & exit /b 1)
del msgina.obj
goto :eof
