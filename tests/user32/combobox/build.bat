@echo off
rem Build the combobox fixture of the user32 group, tests\user32\combobox,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === combobox
cd /d "%~dp0"
call ..\..\common\stamp.bat combobox.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% combobox.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: combobox failed & exit /b 1)
del combobox.obj
goto :eof

