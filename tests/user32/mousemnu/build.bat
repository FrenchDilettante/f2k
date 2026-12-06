@echo off
rem Build the mousemnu fixture of the user32 group, tests\user32\mousemnu,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem mousemnu's menu bar: rc compiles mousemnu.rc into mousemnu.res,
rem which links into the program.

echo === mousemnu
cd /d "%~dp0"
for %%I in (rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: rc.exe not found on PATH - mousemnu needs the resource compiler
    exit /b 1
)
call ..\..\common\stamp.bat mousemnu.c
rc mousemnu.rc
if errorlevel 1 (echo %~nx0: mousemnu's rc failed & exit /b 1)
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% mousemnu.c mousemnu.res user32.lib
if errorlevel 1 (echo %~nx0: mousemnu failed & exit /b 1)
del mousemnu.obj mousemnu.res
goto :eof
