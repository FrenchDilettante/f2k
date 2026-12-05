@echo off
rem Build the ttfont fixture of the gdi32 group, tests\gdi32\ttfont,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem ttfont's font, f2ktahom.ttf, is checked in beside its source (made
rem from fonts\tahoma.ttf by scripts\font_rename.py): nothing to build.

echo === ttfont
cd /d "%~dp0"
call ..\..\common\stamp.bat ttfont.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ttfont.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: ttfont failed & exit /b 1)
del ttfont.obj
goto :eof

