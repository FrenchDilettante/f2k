@echo off
rem Build the shutparm fixture of the kernel32 group, tests\kernel32\shutparm,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem shutparm's companion program, shutkid.exe (the child its child
rem section starts), builds beside it with no source stamp; both with
rem /MD.

echo === shutparm
cd /d "%~dp0"
cl /nologo /MD shutkid.c
if errorlevel 1 (echo %~nx0: shutkid failed & exit /b 1)
call ..\..\common\stamp.bat shutparm.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% shutparm.c
if errorlevel 1 (echo %~nx0: shutparm failed & exit /b 1)
del shutparm.obj shutkid.obj
goto :eof

