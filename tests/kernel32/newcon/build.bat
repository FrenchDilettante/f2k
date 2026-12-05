@echo off
rem Build the newcon fixture of the kernel32 group, tests\kernel32\newcon,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem newcon's companion program, conkid.exe (the child its sections start),
rem builds beside it with no source stamp; both with /MD.

echo === newcon
cd /d "%~dp0"
cl /nologo /MD conkid.c
if errorlevel 1 (echo %~nx0: conkid failed & exit /b 1)
call ..\..\common\stamp.bat newcon.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% newcon.c
if errorlevel 1 (echo %~nx0: newcon failed & exit /b 1)
del newcon.obj conkid.obj
goto :eof

