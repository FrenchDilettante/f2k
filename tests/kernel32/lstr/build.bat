@echo off
rem Build the lstr fixture of the kernel32 group, tests\kernel32\lstr,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === lstr
cd /d "%~dp0"
call ..\..\common\stamp.bat lstr.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% lstr.c
if errorlevel 1 (echo %~nx0: lstr failed & exit /b 1)
del lstr.obj
goto :eof

