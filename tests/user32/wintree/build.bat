@echo off
rem Build the wintree fixture of the user32 group, tests\user32\wintree,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === wintree
cd /d "%~dp0"
call ..\..\common\stamp.bat wintree.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wintree.c user32.lib
if errorlevel 1 (echo %~nx0: wintree failed & exit /b 1)
del wintree.obj
goto :eof

