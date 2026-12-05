@echo off
rem Build the manythrd fixture of the kernel32 group, tests\kernel32\manythrd,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem manythrd: a 64 KiB stack reservation, which each of its 2,000 threads
rem takes, so that their stacks fit the address space.

echo === manythrd
cd /d "%~dp0"
call ..\..\common\stamp.bat manythrd.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% manythrd.c /link /STACK:0x10000,0x1000
if errorlevel 1 (echo %~nx0: manythrd failed & exit /b 1)
del manythrd.obj
goto :eof

