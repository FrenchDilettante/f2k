@echo off
rem Build the controls fixture of the user32 group, tests\user32\controls,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === controls
cd /d "%~dp0"
call ..\..\common\stamp.bat controls.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% controls.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: controls failed & exit /b 1)
del controls.obj
goto :eof

