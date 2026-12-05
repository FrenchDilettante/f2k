@echo off
rem Build the vmedge fixture of the kernel32 group, tests\kernel32\vmedge,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === vmedge
cd /d "%~dp0"
call ..\..\common\stamp.bat vmedge.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% vmedge.c kernel32.lib
if errorlevel 1 (echo %~nx0: vmedge failed & exit /b 1)
del vmedge.obj
goto :eof
