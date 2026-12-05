@echo off
rem Build the threads fixture of the kernel32 group, tests\kernel32\threads,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem threads' companion program, stackkid.exe (the child its stacksize
rem section starts), builds beside it with no source stamp, linked
rem with a 4 MiB stack reservation; both with /MT.

echo === threads
cd /d "%~dp0"
cl /nologo /MT stackkid.c /link /STACK:0x400000
if errorlevel 1 (echo %~nx0: stackkid failed & exit /b 1)
call ..\..\common\stamp.bat threads.c
cl /nologo /MT /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% threads.c
if errorlevel 1 (echo %~nx0: threads failed & exit /b 1)
del threads.obj stackkid.obj
goto :eof

