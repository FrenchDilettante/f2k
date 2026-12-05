@echo off
rem Build the atom fixture of the kernel32 group, tests\kernel32\atom,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === atom
cd /d "%~dp0"
call ..\..\common\stamp.bat atom.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% atom.c
if errorlevel 1 (echo %~nx0: atom failed & exit /b 1)
del atom.obj
goto :eof
