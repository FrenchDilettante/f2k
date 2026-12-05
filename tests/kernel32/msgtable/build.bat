@echo off
rem Build the msgtable fixture of the kernel32 group, tests\kernel32\msgtable,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem msgtable's message table: mc compiles msgtable.mc (-U: the texts in
rem Unicode, as cmd.exe's are) into msgtable.rc and MSG00409.bin, rc
rem compiles those into msgtable.res, which links into the program.

echo === msgtable
cd /d "%~dp0"
for %%I in (mc.exe rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: %%I not found on PATH - msgtable needs the message and resource compilers
    exit /b 1
)
call ..\..\common\stamp.bat msgtable.c
mc -U msgtable.mc
if errorlevel 1 (echo %~nx0: msgtable's mc failed & exit /b 1)
rc msgtable.rc
if errorlevel 1 (echo %~nx0: msgtable's rc failed & exit /b 1)
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% msgtable.c msgtable.res
if errorlevel 1 (echo %~nx0: msgtable failed & exit /b 1)
del msgtable.obj msgtable.res msgtable.rc msgtable.h MSG00409.bin
goto :eof

