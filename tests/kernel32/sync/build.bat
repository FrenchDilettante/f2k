@echo off
rem Build the sync fixture of the kernel32 group, tests\kernel32\sync,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === sync
cd /d "%~dp0"
call ..\..\common\stamp.bat sync.c
cl /nologo /MT /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% sync.c
if errorlevel 1 (echo %~nx0: sync failed & exit /b 1)
del sync.obj
goto :eof

