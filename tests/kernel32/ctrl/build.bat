@echo off
rem Build the ctrl fixture of the kernel32 group, tests\kernel32\ctrl,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem ctrl's companion program, ctrlkid.exe (the child its sections start),
rem builds beside it with no source stamp; both with /MD.

echo === ctrl
cd /d "%~dp0"
cl /nologo /MD ctrlkid.c
if errorlevel 1 (echo %~nx0: ctrlkid failed & exit /b 1)
call ..\..\common\stamp.bat ctrl.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ctrl.c
if errorlevel 1 (echo %~nx0: ctrl failed & exit /b 1)
del ctrl.obj ctrlkid.obj
goto :eof

