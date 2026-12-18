@echo off
rem Build the secpkg fixture of the secur32 group, tests\secur32\secpkg,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === secpkg
cd /d "%~dp0"
call ..\..\common\stamp.bat secpkg.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% secpkg.c
if errorlevel 1 (echo %~nx0: secpkg failed & exit /b 1)
del secpkg.obj
goto :eof
