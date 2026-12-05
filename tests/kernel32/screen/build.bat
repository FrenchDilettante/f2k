@echo off
rem Build the screen fixture of the kernel32 group, tests\kernel32\screen,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === screen
cd /d "%~dp0"
call ..\..\common\stamp.bat screen.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% screen.c
if errorlevel 1 (echo %~nx0: screen failed & exit /b 1)
del screen.obj
goto :eof

