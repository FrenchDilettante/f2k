@echo off
rem Build the props fixture of the user32 group, tests\user32\props,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === props
cd /d "%~dp0"
call ..\..\common\stamp.bat props.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% props.c user32.lib
if errorlevel 1 (echo %~nx0: props failed & exit /b 1)
del props.obj
goto :eof

