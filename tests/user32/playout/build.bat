@echo off
rem Build the playout fixture of the user32 group, tests\user32\playout,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === playout
cd /d "%~dp0"
call ..\..\common\stamp.bat playout.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% playout.c
if errorlevel 1 (echo %~nx0: playout failed & exit /b 1)
del playout.obj
goto :eof
