@echo off
rem Build the clipbrd fixture of the user32 group, tests\user32\clipbrd,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === clipbrd
cd /d "%~dp0"
call ..\..\common\stamp.bat clipbrd.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% clipbrd.c user32.lib
if errorlevel 1 (echo %~nx0: clipbrd failed & exit /b 1)
del clipbrd.obj
goto :eof

