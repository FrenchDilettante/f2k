@echo off
rem Build the icons fixture of the user32 group, tests\user32\icons,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === icons
cd /d "%~dp0"
for %%I in (rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: rc.exe not found on PATH - icons needs the resource compiler
    exit /b 1
)
call ..\..\common\stamp.bat icons.c
rc icons.rc
if errorlevel 1 (echo %~nx0: icons's rc failed & exit /b 1)
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% icons.c icons.res user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: icons failed & exit /b 1)
del icons.obj icons.res
goto :eof

