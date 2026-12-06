@echo off
rem Build the ncmouse fixture of the user32 group, tests\user32\ncmouse,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === ncmouse
cd /d "%~dp0"
call ..\..\common\stamp.bat ncmouse.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ncmouse.c user32.lib
if errorlevel 1 (echo %~nx0: ncmouse failed & exit /b 1)
del ncmouse.obj
goto :eof
