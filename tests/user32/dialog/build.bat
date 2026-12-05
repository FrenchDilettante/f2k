@echo off
rem Build the dialog fixture of the user32 group, tests\user32\dialog,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem dialog's dialogs: rc compiles dialog.rc into dialog.res, which
rem links into the program.

echo === dialog
cd /d "%~dp0"
for %%I in (rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: rc.exe not found on PATH - dialog needs the resource compiler
    exit /b 1
)
call ..\..\common\stamp.bat dialog.c
rc dialog.rc
if errorlevel 1 (echo %~nx0: dialog's rc failed & exit /b 1)
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dialog.c dialog.res user32.lib
if errorlevel 1 (echo %~nx0: dialog failed & exit /b 1)
del dialog.obj dialog.res
goto :eof

