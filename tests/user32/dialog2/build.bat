@echo off
rem Build the dialog2 fixture of the user32 group, tests\user32\dialog2,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === dialog2
cd /d "%~dp0"
call ..\..\common\stamp.bat dialog2.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dialog2.c user32.lib
if errorlevel 1 (echo %~nx0: dialog2 failed & exit /b 1)
del dialog2.obj
goto :eof

