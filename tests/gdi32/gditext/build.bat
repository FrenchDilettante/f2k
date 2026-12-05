@echo off
rem Build the gditext fixture of the gdi32 group, tests\gdi32\gditext,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === gditext
cd /d "%~dp0"
call ..\..\common\stamp.bat gditext.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% gditext.c gdi32.lib
if errorlevel 1 (echo %~nx0: gditext failed & exit /b 1)
del gditext.obj
goto :eof

