@echo off
rem Build the fscache fixture of the kernel32 group, tests\kernel32\fscache,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === fscache
cd /d "%~dp0"
call ..\..\common\stamp.bat fscache.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% fscache.c
if errorlevel 1 (echo %~nx0: fscache failed & exit /b 1)
del fscache.obj
goto :eof

