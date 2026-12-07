@echo off
rem Build the rawdisk fixture of the kernel32 group, tests\kernel32\rawdisk,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === rawdisk
cd /d "%~dp0"
call ..\..\common\stamp.bat rawdisk.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% rawdisk.c kernel32.lib
if errorlevel 1 (echo %~nx0: rawdisk failed & exit /b 1)
del rawdisk.obj
goto :eof
