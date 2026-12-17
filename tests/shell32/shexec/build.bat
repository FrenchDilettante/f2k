@echo off
rem Build the shexec fixture of the shell32 group, tests\shell32\shexec,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.
rem Every shell32 export is resolved through GetProcAddress, so no shell32.lib.

echo === shexec
cd /d "%~dp0"
call ..\..\common\stamp.bat shexec.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% shexec.c
if errorlevel 1 (echo %~nx0: shexec failed & exit /b 1)
del shexec.obj
goto :eof
