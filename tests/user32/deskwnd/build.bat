@echo off
rem Build the deskwnd fixture of the user32 group, tests\user32\deskwnd,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === deskwnd
cd /d "%~dp0"
call ..\..\common\stamp.bat deskwnd.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% deskwnd.c user32.lib
if errorlevel 1 (echo %~nx0: deskwnd failed & exit /b 1)
del deskwnd.obj
goto :eof
