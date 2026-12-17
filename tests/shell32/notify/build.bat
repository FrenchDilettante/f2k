@echo off
rem Build the notify fixture of the shell32 group, tests\shell32\notify,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.
rem Every shell32 export is resolved through GetProcAddress, so no shell32.lib;
rem user32.lib is for the fixture's own window (the notification calls).

echo === notify
cd /d "%~dp0"
call ..\..\common\stamp.bat notify.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% notify.c user32.lib
if errorlevel 1 (echo %~nx0: notify failed & exit /b 1)
del notify.obj
goto :eof
