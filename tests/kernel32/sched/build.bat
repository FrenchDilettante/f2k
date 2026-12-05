@echo off
rem Build the sched fixture of the kernel32 group, tests\kernel32\sched,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === sched
cd /d "%~dp0"
call ..\..\common\stamp.bat sched.c
cl /nologo /MT /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% sched.c
if errorlevel 1 (echo %~nx0: sched failed & exit /b 1)
del sched.obj
goto :eof

