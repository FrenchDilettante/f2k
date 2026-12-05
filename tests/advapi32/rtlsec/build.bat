@echo off
rem Build the rtlsec fixture of the advapi32 group, tests\advapi32\rtlsec,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === rtlsec
cd /d "%~dp0"
call ..\..\common\stamp.bat rtlsec.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% rtlsec.c advapi32.lib
if errorlevel 1 (echo %~nx0: rtlsec failed & exit /b 1)
del rtlsec.obj
goto :eof

