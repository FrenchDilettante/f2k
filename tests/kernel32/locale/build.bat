@echo off
rem Build the locale fixture of the kernel32 group, tests\kernel32\locale,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === locale
cd /d "%~dp0"
call ..\..\common\stamp.bat locale.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% locale.c
if errorlevel 1 (echo %~nx0: locale failed & exit /b 1)
del locale.obj
goto :eof

