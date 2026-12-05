@echo off
rem Build the manyproc fixture of the kernel32 group, tests\kernel32\manyproc,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem manyproc's companion program, mpkid.exe (the child its sections start,
rem hundreds at once): no C runtime and a 64 KiB stack reservation, so
rem that each costs the machine as little as a process can.

echo === manyproc
cd /d "%~dp0"
cl /nologo mpkid.c /link /NODEFAULTLIB /ENTRY:KidMain /SUBSYSTEM:CONSOLE /STACK:0x10000,0x1000 kernel32.lib
if errorlevel 1 (echo %~nx0: mpkid failed & exit /b 1)
call ..\..\common\stamp.bat manyproc.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% manyproc.c
if errorlevel 1 (echo %~nx0: manyproc failed & exit /b 1)
del manyproc.obj mpkid.obj
goto :eof

