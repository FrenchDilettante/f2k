@echo off
rem Build the focus2 fixture of the user32 group, tests\user32\focus2,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === focus2
cd /d "%~dp0"
call ..\..\common\stamp.bat focus2.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% focus2.c user32.lib
if errorlevel 1 (echo %~nx0: focus2 failed & exit /b 1)
del focus2.obj
goto :eof

