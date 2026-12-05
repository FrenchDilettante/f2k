@echo off
rem Build the keymap fixture of the user32 group, tests\user32\keymap,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === keymap
cd /d "%~dp0"
call ..\..\common\stamp.bat keymap.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% keymap.c user32.lib
if errorlevel 1 (echo %~nx0: keymap failed & exit /b 1)
del keymap.obj
goto :eof

