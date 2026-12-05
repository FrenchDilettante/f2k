@echo off
rem Build the keyinput fixture of the user32 group, tests\user32\keyinput,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === keyinput
cd /d "%~dp0"
call ..\..\common\stamp.bat keyinput.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% keyinput.c user32.lib
if errorlevel 1 (echo %~nx0: keyinput failed & exit /b 1)
del keyinput.obj
goto :eof

