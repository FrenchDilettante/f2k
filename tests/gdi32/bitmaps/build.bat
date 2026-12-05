@echo off
rem Build the bitmaps fixture of the gdi32 group, tests\gdi32\bitmaps,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem bitmaps's bitmap: rc compiles bitmaps.rc (with bitmaps.bmp, checked in
rem beside it) into bitmaps.res, which links into the program; /MD.

echo === bitmaps
cd /d "%~dp0"
for %%I in (rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: rc.exe not found on PATH - bitmaps needs the resource compiler
    exit /b 1
)
call ..\..\common\stamp.bat bitmaps.c
rc bitmaps.rc
if errorlevel 1 (echo %~nx0: bitmaps's rc failed & exit /b 1)
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% bitmaps.c bitmaps.res user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: bitmaps failed & exit /b 1)
del bitmaps.obj bitmaps.res
goto :eof

