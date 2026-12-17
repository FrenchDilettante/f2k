@echo off
rem Build the browse fixture of the shell32 group, tests\shell32\browse,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.
rem Every shell32 export is resolved through GetProcAddress, so no shell32.lib.

echo === browse
cd /d "%~dp0"
call ..\..\common\stamp.bat browse.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% browse.c
if errorlevel 1 (echo %~nx0: browse failed & exit /b 1)
del browse.obj
goto :eof
