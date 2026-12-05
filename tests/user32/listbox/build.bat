@echo off
rem Build the listbox fixture of the user32 group, tests\user32\listbox,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === listbox
cd /d "%~dp0"
call ..\..\common\stamp.bat listbox.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% listbox.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: listbox failed & exit /b 1)
del listbox.obj
goto :eof

