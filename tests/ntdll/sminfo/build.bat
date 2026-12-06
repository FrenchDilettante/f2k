@echo off
rem Build the sminfo fixture of the ntdll group, tests\ntdll\sminfo,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === sminfo
cd /d "%~dp0"
call ..\..\common\stamp.bat sminfo.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% sminfo.c advapi32.lib
if errorlevel 1 (echo %~nx0: sminfo failed & exit /b 1)
del sminfo.obj
goto :eof
