@echo off
rem Build the csrinfo fixture of the kernel32 group, tests\kernel32\csrinfo,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === csrinfo
cd /d "%~dp0"
call ..\..\common\stamp.bat csrinfo.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% csrinfo.c user32.lib
if errorlevel 1 (echo %~nx0: csrinfo failed & exit /b 1)
del csrinfo.obj
goto :eof
