@echo off
rem Build the endsess fixture of the user32 group, tests\user32\endsess,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem endsess's companion program, endkid.exe (F2K's own boots of the
rem session's end run it; the capture never does), builds beside it
rem with no source stamp; both with /MD.

echo === endsess
cd /d "%~dp0"
cl /nologo /MD endkid.c user32.lib
if errorlevel 1 (echo %~nx0: endkid failed & exit /b 1)
call ..\..\common\stamp.bat endsess.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% endsess.c user32.lib
if errorlevel 1 (echo %~nx0: endsess failed & exit /b 1)
del endsess.obj endkid.obj
goto :eof

