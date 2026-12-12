@echo off
rem Build the btnctl fixture of the user32 group, tests\user32\btnctl,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === btnctl
cd /d "%~dp0"
call ..\..\common\stamp.bat btnctl.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% btnctl.c
if errorlevel 1 (echo %~nx0: btnctl failed ^& exit /b 1)
del btnctl.obj
goto :eof
