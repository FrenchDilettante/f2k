@echo off
rem Build the console fixture of the kernel32 group, tests\kernel32\console,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === console
cd /d "%~dp0"
call ..\..\common\stamp.bat console.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% console.c
if errorlevel 1 (echo %~nx0: console failed & exit /b 1)
del console.obj
goto :eof

