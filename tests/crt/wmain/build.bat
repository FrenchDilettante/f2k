@echo off
rem Build the wmain fixture of the crt group, tests\crt\wmain,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem wmain's main is wmain: the linker picks wmainCRTStartup.

echo === wmain
cd /d "%~dp0"
call ..\..\common\stamp.bat wmain.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wmain.c
if errorlevel 1 (echo %~nx0: wmain failed & exit /b 1)
del wmain.obj
goto :eof

