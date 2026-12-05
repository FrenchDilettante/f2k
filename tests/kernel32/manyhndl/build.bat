@echo off
rem Build the manyhndl fixture of the kernel32 group, tests\kernel32\manyhndl,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === manyhndl
cd /d "%~dp0"
call ..\..\common\stamp.bat manyhndl.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% manyhndl.c
if errorlevel 1 (echo %~nx0: manyhndl failed & exit /b 1)
del manyhndl.obj
goto :eof

