@echo off
rem Build the wsprintf fixture of the user32 group, tests\user32\wsprintf,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === wsprintf
cd /d "%~dp0"
call ..\..\common\stamp.bat wsprintf.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wsprintf.c user32.lib
if errorlevel 1 (echo %~nx0: wsprintf failed & exit /b 1)
del wsprintf.obj
goto :eof

