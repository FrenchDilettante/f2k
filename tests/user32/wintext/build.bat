@echo off
rem Build the wintext fixture of the user32 group, tests\user32\wintext,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === wintext
cd /d "%~dp0"
call ..\..\common\stamp.bat wintext.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wintext.c user32.lib
if errorlevel 1 (echo %~nx0: wintext failed & exit /b 1)
del wintext.obj
goto :eof

