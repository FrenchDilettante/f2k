@echo off
rem Build the utility fixture of the kernel32 group, tests\kernel32\utility,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === utility
cd /d "%~dp0"
call ..\..\common\stamp.bat utility.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% utility.c
if errorlevel 1 (echo %~nx0: utility failed & exit /b 1)
del utility.obj
goto :eof

