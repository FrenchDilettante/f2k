@echo off
rem Build the exitwin fixture of the user32 group, tests\user32\exitwin,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === exitwin
cd /d "%~dp0"
call ..\..\common\stamp.bat exitwin.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% exitwin.c user32.lib advapi32.lib
if errorlevel 1 (echo %~nx0: exitwin failed & exit /b 1)
del exitwin.obj
goto :eof

