@echo off
rem Build the files fixture of the kernel32 group, tests\kernel32\files,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === files
cd /d "%~dp0"
call ..\..\common\stamp.bat files.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% files.c
if errorlevel 1 (echo %~nx0: files failed & exit /b 1)
del files.obj
goto :eof

