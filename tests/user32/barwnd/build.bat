@echo off
rem Build the barwnd fixture of the user32 group, tests\user32\barwnd,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === barwnd
cd /d "%~dp0"
call ..\..\common\stamp.bat barwnd.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% barwnd.c user32.lib
if errorlevel 1 (echo %~nx0: barwnd failed & exit /b 1)
del barwnd.obj
goto :eof
