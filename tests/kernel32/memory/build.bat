@echo off
rem Build the memory fixture of the kernel32 group, tests\kernel32\memory,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === memory
cd /d "%~dp0"
call ..\..\common\stamp.bat memory.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% memory.c
if errorlevel 1 (echo %~nx0: memory failed & exit /b 1)
del memory.obj
goto :eof

