@echo off
rem Build the manywin fixture of the user32 group, tests\user32\manywin,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === manywin
cd /d "%~dp0"
call ..\..\common\stamp.bat manywin.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% manywin.c user32.lib
if errorlevel 1 (echo %~nx0: manywin failed & exit /b 1)
del manywin.obj
goto :eof

