@echo off
rem Build the fswrite fixture of the kernel32 group, tests\kernel32\fswrite,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === fswrite
cd /d "%~dp0"
call ..\..\common\stamp.bat fswrite.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% fswrite.c
if errorlevel 1 (echo %~nx0: fswrite failed & exit /b 1)
del fswrite.obj
goto :eof

