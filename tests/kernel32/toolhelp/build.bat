@echo off
rem Build the toolhelp fixture of the kernel32 group, tests\kernel32\toolhelp,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem toolhelp's companion program, thkid.exe (the child its child section
rem starts), builds beside it with no source stamp; both with /MD.

echo === toolhelp
cd /d "%~dp0"
cl /nologo /MD thkid.c
if errorlevel 1 (echo %~nx0: thkid failed & exit /b 1)
call ..\..\common\stamp.bat toolhelp.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% toolhelp.c
if errorlevel 1 (echo %~nx0: toolhelp failed & exit /b 1)
del toolhelp.obj thkid.obj
goto :eof

