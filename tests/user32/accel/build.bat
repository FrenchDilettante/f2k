@echo off
rem Build the accel fixture of the user32 group, tests\user32\accel,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem accel's accelerator table and menu: rc compiles accel.rc into accel.res, which
rem links into the program.

echo === accel
cd /d "%~dp0"
for %%I in (rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: rc.exe not found on PATH - accel needs the resource compiler
    exit /b 1
)
call ..\..\common\stamp.bat accel.c
rc accel.rc
if errorlevel 1 (echo %~nx0: accel's rc failed & exit /b 1)
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% accel.c accel.res user32.lib
if errorlevel 1 (echo %~nx0: accel failed & exit /b 1)
del accel.obj accel.res
goto :eof

