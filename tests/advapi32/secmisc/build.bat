@echo off
rem Build the secmisc fixture of the advapi32 group, tests\advapi32\secmisc,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === secmisc
cd /d "%~dp0"
call ..\..\common\stamp.bat secmisc.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% secmisc.c advapi32.lib
if errorlevel 1 (echo %~nx0: secmisc failed & exit /b 1)
del secmisc.obj
goto :eof
