@echo off
rem Build the privchk fixture of the advapi32 group, tests\advapi32\privchk,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === privchk
cd /d "%~dp0"
call ..\..\common\stamp.bat privchk.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% privchk.c advapi32.lib
if errorlevel 1 (echo %~nx0: privchk failed & exit /b 1)
del privchk.obj
goto :eof

