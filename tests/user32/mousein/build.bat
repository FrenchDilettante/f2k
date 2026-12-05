@echo off
rem Build the mousein fixture of the user32 group, tests\user32\mousein,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === mousein
cd /d "%~dp0"
call ..\..\common\stamp.bat mousein.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% mousein.c user32.lib
if errorlevel 1 (echo %~nx0: mousein failed & exit /b 1)
del mousein.obj
goto :eof

