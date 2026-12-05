@echo off
rem Build the vmdemand fixture of the kernel32 group, tests\kernel32\vmdemand,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === vmdemand
cd /d "%~dp0"
call ..\..\common\stamp.bat vmdemand.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% vmdemand.c kernel32.lib
if errorlevel 1 (echo %~nx0: vmdemand failed & exit /b 1)
del vmdemand.obj
goto :eof
