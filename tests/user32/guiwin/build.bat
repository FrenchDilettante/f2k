@echo off
rem Build the guiwin fixture of the user32 group, tests\user32\guiwin,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === guiwin
cd /d "%~dp0"
call ..\..\common\stamp.bat guiwin.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guiwin.c user32.lib
if errorlevel 1 (echo %~nx0: guiwin failed & exit /b 1)
del guiwin.obj
goto :eof

