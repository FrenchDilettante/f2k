@echo off
rem Build the caret fixture of the user32 group, tests\user32\caret,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === caret
cd /d "%~dp0"
call ..\..\common\stamp.bat caret.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% caret.c user32.lib
if errorlevel 1 (echo %~nx0: caret failed & exit /b 1)
del caret.obj
goto :eof

