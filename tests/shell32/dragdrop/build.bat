@echo off
rem Build the dragdrop fixture of the shell32 group, tests\shell32\dragdrop,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.
rem Every shell32 export is resolved through GetProcAddress, so no shell32.lib;
rem user32.lib is for the fixture's own window (DragAcceptFiles).

echo === dragdrop
cd /d "%~dp0"
call ..\..\common\stamp.bat dragdrop.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dragdrop.c user32.lib
if errorlevel 1 (echo %~nx0: dragdrop failed & exit /b 1)
del dragdrop.obj
goto :eof
