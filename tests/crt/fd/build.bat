@echo off
rem Build the fd fixture of the crt group, tests\crt\fd,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === fd
cd /d "%~dp0"
call ..\..\common\stamp.bat fd.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% fd.c
if errorlevel 1 (echo %~nx0: fd failed & exit /b 1)
del fd.obj
goto :eof

