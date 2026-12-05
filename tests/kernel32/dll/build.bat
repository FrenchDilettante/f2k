@echo off
rem Build the dll fixture of the kernel32 group, tests\kernel32\dll,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === dll
cd /d "%~dp0"
cl /nologo /LD f2kcom.c /link /NODEFAULTLIB /NOENTRY /DEF:f2kcom.def
if errorlevel 1 (echo %~nx0: f2kcom failed & exit /b 1)
del f2kcom.obj f2kcom.lib f2kcom.exp
call ..\..\common\stamp.bat dll.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dll.c
if errorlevel 1 (echo %~nx0: dll failed & exit /b 1)
del dll.obj
goto :eof

