@echo off
rem Build the spawn fixture of the kernel32 group, tests\kernel32\spawn,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem spawn's companion program, spawnkid.exe (the child every section
rem starts), builds beside it with no source stamp; both with /MD.

echo === spawn
cd /d "%~dp0"
cl /nologo /MD spawnkid.c
if errorlevel 1 (echo %~nx0: spawnkid failed & exit /b 1)
call ..\..\common\stamp.bat spawn.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% spawn.c
if errorlevel 1 (echo %~nx0: spawn failed & exit /b 1)
del spawn.obj spawnkid.obj
goto :eof

