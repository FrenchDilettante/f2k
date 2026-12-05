@echo off
rem Build the lineedit fixture of the kernel32 group, tests\kernel32\lineedit,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === lineedit
cd /d "%~dp0"
call ..\..\common\stamp.bat lineedit.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% lineedit.c
if errorlevel 1 (echo %~nx0: lineedit failed & exit /b 1)
del lineedit.obj
goto :eof

