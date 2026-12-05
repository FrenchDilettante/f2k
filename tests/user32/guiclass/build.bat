@echo off
rem Build the guiclass fixture of the user32 group, tests\user32\guiclass,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === guiclass
cd /d "%~dp0"
call ..\..\common\stamp.bat guiclass.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guiclass.c user32.lib
if errorlevel 1 (echo %~nx0: guiclass failed & exit /b 1)
del guiclass.obj
goto :eof

