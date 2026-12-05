@echo off
rem Build the sdacl fixture of the advapi32 group, tests\advapi32\sdacl,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === sdacl
cd /d "%~dp0"
call ..\..\common\stamp.bat sdacl.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% sdacl.c advapi32.lib
if errorlevel 1 (echo %~nx0: sdacl failed & exit /b 1)
del sdacl.obj
goto :eof

