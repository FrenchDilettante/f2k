@echo off
rem Build the chars fixture of the user32 group, tests\user32\chars,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === chars
cd /d "%~dp0"
call ..\..\common\stamp.bat chars.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% chars.c user32.lib
if errorlevel 1 (echo %~nx0: chars failed & exit /b 1)
del chars.obj
goto :eof

