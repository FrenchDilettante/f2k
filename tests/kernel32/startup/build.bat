@echo off
rem Build the startup fixture of the kernel32 group, tests\kernel32\startup,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === startup
cd /d "%~dp0"
call ..\..\common\stamp.bat startup.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% startup.c kernel32.lib
if errorlevel 1 (echo %~nx0: startup failed & exit /b 1)
del startup.obj
goto :eof
