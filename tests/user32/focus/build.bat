@echo off
rem Build the focus fixture of the user32 group, tests\user32\focus,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === focus
cd /d "%~dp0"
call ..\..\common\stamp.bat focus.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% focus.c user32.lib
if errorlevel 1 (echo %~nx0: focus failed & exit /b 1)
del focus.obj
goto :eof

