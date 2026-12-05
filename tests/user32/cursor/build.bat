@echo off
rem Build the cursor fixture of the user32 group, tests\user32\cursor,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === cursor
cd /d "%~dp0"
call ..\..\common\stamp.bat cursor.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% cursor.c user32.lib
if errorlevel 1 (echo %~nx0: cursor failed & exit /b 1)
del cursor.obj
goto :eof

