@echo off
rem Build the wrkarea fixture of the user32 group, tests\user32\wrkarea,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === wrkarea
cd /d "%~dp0"
call ..\..\common\stamp.bat wrkarea.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wrkarea.c user32.lib
if errorlevel 1 (echo %~nx0: wrkarea failed & exit /b 1)
del wrkarea.obj
goto :eof
