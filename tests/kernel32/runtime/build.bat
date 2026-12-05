@echo off
rem Build the runtime fixture of the kernel32 group, tests\kernel32\runtime,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === runtime
cd /d "%~dp0"
call ..\..\common\stamp.bat runtime.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% runtime.c
if errorlevel 1 (echo %~nx0: runtime failed & exit /b 1)
del runtime.obj
goto :eof

