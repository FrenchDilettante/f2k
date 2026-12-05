@echo off
rem Build the seh fixture of the crt group, tests\crt\seh,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === seh
cd /d "%~dp0"
call ..\..\common\stamp.bat seh.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% seh.c
if errorlevel 1 (echo %~nx0: seh failed & exit /b 1)
del seh.obj
goto :eof

