@echo off
rem Build the registry fixture of the advapi32 group, tests\advapi32\registry,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === registry
cd /d "%~dp0"
call ..\..\common\stamp.bat registry.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% registry.c advapi32.lib
if errorlevel 1 (echo %~nx0: registry failed & exit /b 1)
del registry.obj
goto :eof

