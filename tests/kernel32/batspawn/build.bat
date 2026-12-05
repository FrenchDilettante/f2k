@echo off
rem Build the batspawn fixture of the kernel32 group, tests\kernel32\batspawn,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem batspawn's companion program, blkid.exe (the stand-in command
rem processor its sections point ComSpec at and copy as cmd.exe), builds
rem beside it with no source stamp; both with /MD.

echo === batspawn
cd /d "%~dp0"
cl /nologo /MD blkid.c
if errorlevel 1 (echo %~nx0: blkid failed & exit /b 1)
call ..\..\common\stamp.bat batspawn.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% batspawn.c
if errorlevel 1 (echo %~nx0: batspawn failed & exit /b 1)
del batspawn.obj blkid.obj
goto :eof

