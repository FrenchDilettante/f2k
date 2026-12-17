@echo off
rem Build the cnotify fixture of the shell32 group, tests\shell32\cnotify,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.
rem Every shell32 export is resolved through GetProcAddress, so no shell32.lib;
rem user32.lib is for the fixture's own window (the registration).

echo === cnotify
cd /d "%~dp0"
call ..\..\common\stamp.bat cnotify.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% cnotify.c user32.lib
if errorlevel 1 (echo %~nx0: cnotify failed & exit /b 1)
del cnotify.obj
goto :eof
