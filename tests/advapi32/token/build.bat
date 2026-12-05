@echo off
rem Build the token fixture of the advapi32 group, tests\advapi32\token,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === token
cd /d "%~dp0"
call ..\..\common\stamp.bat token.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% token.c advapi32.lib
if errorlevel 1 (echo %~nx0: token failed & exit /b 1)
del token.obj
goto :eof

