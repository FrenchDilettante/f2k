@echo off
rem Build the profile fixture of the kernel32 group, tests\kernel32\profile,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem profile's profile.ini, the private profile it reads, is checked in
rem beside its source: nothing to build.

echo === profile
cd /d "%~dp0"
call ..\..\common\stamp.bat profile.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% profile.c
if errorlevel 1 (echo %~nx0: profile failed & exit /b 1)
del profile.obj
goto :eof

