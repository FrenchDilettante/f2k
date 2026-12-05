@echo off
rem Build the menus fixture of the user32 group, tests\user32\menus,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem menus's menu: rc compiles menus.rc into menus.res, which
rem links into the program.

echo === menus
cd /d "%~dp0"
for %%I in (rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: rc.exe not found on PATH - menus needs the resource compiler
    exit /b 1
)
call ..\..\common\stamp.bat menus.c
rc menus.rc
if errorlevel 1 (echo %~nx0: menus's rc failed & exit /b 1)
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% menus.c menus.res user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: menus failed & exit /b 1)
del menus.obj menus.res
goto :eof

