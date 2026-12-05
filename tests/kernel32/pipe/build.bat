@echo off
rem Build the pipe fixture of the kernel32 group, tests\kernel32\pipe,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem pipe's companion program, pipekid.exe (the child its sections start,
rem and the stand-in command processor its popen section points COMSPEC
rem at), builds beside it with no source stamp; both with /MD.

echo === pipe
cd /d "%~dp0"
cl /nologo /MD pipekid.c
if errorlevel 1 (echo %~nx0: pipekid failed & exit /b 1)
call ..\..\common\stamp.bat pipe.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% pipe.c
if errorlevel 1 (echo %~nx0: pipe failed & exit /b 1)
del pipe.obj pipekid.obj
goto :eof

