@echo off
rem Build the keysec fixture of the advapi32 group, tests\advapi32\keysec,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === keysec
cd /d "%~dp0"
call ..\..\common\stamp.bat keysec.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% keysec.c advapi32.lib
if errorlevel 1 (echo %~nx0: keysec failed & exit /b 1)
del keysec.obj
goto :eof

